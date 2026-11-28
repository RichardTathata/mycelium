"""
Claims: the edges a node's own view cannot see, closed by deciding each record and message index once,
fleet-wide. Two ``FakeGateway``s sharing one ``decided`` dict are two nodes of one fleet — each with its
own rows, which a test holds back to make a node that is behind — and one set of claims no node can
decide twice, which is what a quorum gives the real store (``tests/test_live.py`` runs it on a mesh).
"""

from __future__ import annotations

import json

import pytest
from strands import Agent
from strands.types.exceptions import SessionException
from strands.types.session import SessionAgent

from fakes import FakeGateway, ScriptedModel
from strands_session_mycelium import IncompleteSession, MyceliumSessionManager, MyceliumSessionRepository, StaleWriter

MSG = "strands/s1/agent/planner/msg/{:010d}"
AGENT = "strands/s1/agent/planner"


def fleet() -> tuple[FakeGateway, FakeGateway]:
    decided: dict[str, bytes] = {}
    return FakeGateway(decided=decided), FakeGateway(decided=decided)


def agent(gw: FakeGateway, replies: list[str], *, writer: str, agent_id: str = "planner", **kw) -> Agent:
    return Agent(agent_id=agent_id, model=ScriptedModel(replies), callback_handler=None,
                 session_manager=MyceliumSessionManager("s1", agent=gw, writer=writer), **kw)


def text(gw: FakeGateway, i: int) -> str:
    return json.loads(gw.rows[MSG.format(i)])["message"]["content"][0]["text"]


def arrive(src: FakeGateway, dst: FakeGateway, keep=lambda k: True) -> None:
    """Gossip: ``src``'s rows reach ``dst`` — those ``keep`` admits."""
    dst.rows.update({k: v for k, v in src.rows.items() if keep(k)})
    dst.seen |= {k for k in src.seen if keep(k)}


def test_a_node_behind_as_a_whole_cannot_write_over_what_it_has_not_seen():
    a, b = fleet()
    agent(a, ["r1", "r2"], writer="node-a")("one")
    agent(a, ["r2"], writer="node-a")("two")  # messages 0..3 on A
    # B holds nothing of A's second turn — not its rows, not its claims — and an older count: it reads a
    # shorter conversation without error, which no view of its own can tell from the whole one.
    late = ("/msg/0000000002", "/msg/0000000003")
    arrive(a, b, keep=lambda k: not k.endswith(late) and "/v/" not in k.rsplit("/agent/", 1)[-1][len("planner"):] or k.endswith("/v/0"))
    b.rows["strands/s1/agent/planner/count"] = b'{"count":2}'
    m = MyceliumSessionManager("s1", agent=b, writer="node-b")
    stale = Agent(agent_id="planner", model=ScriptedModel(["late reply"]), callback_handler=None, session_manager=m)
    assert len(stale.messages) == 2
    with pytest.raises(StaleWriter):
        stale("three")
    assert MSG.format(2) not in b.rows  # B wrote nothing over A's message 2
    with pytest.raises(StaleWriter):  # fenced: its agent state is not written over A's either
        m.repository.update_agent("s1", SessionAgent.from_agent(stale))
    arrive(a, b)
    assert text(b, 2) == "two" and text(b, 3) == "r2"
    # Re-created where the session has arrived, B carries on after A's messages.
    agent(b, ["r3"], writer="node-b")("three")
    assert text(b, 4) == "three"


def test_a_node_that_holds_a_later_claim_but_not_its_row_waits():
    a, b = fleet()
    agent(a, ["r1", "r2"], writer="node-a")("one")
    agent(a, ["r2"], writer="node-a")("two")
    arrive(a, b, keep=lambda k: not k.endswith(("/msg/0000000002", "/msg/0000000003")) or "/claim/" in k)
    with pytest.raises(IncompleteSession) as e:
        agent(b, [], writer="node-b")
    assert e.value.missing == [MSG.format(2)]


def test_the_same_writer_restarted_behind_its_own_writes_cannot_write_over_them():
    """Review finding 1 of 57e405d5: a writer id is not a licence — only the write a claim names is."""
    a, b = fleet()
    agent(a, ["r1"], writer="host-h")("one")
    agent(a, ["r2"], writer="host-h")("two")
    arrive(a, b, keep=lambda k: not k.endswith(("/msg/0000000002", "/msg/0000000003"))
           and not ("/claim/" in k and "/msg/" in k and k.endswith(("2", "3"))) and "/v/" not in k or k.endswith("/v/0"))
    b.rows["strands/s1/agent/planner/count"] = b'{"count":2}'
    with pytest.raises(StaleWriter):
        agent(b, ["late"], writer="host-h")("three")
    arrive(b, a)
    assert text(a, 2) == "two"


def test_an_agent_created_elsewhere_and_not_arrived_is_incomplete_not_new():
    a, b = fleet()
    agent(a, ["r1"], writer="node-a")("one")
    arrive(a, b, keep=lambda k: "/agent/" not in k)  # the session and its claims, not the agent
    with pytest.raises(IncompleteSession):
        agent(b, [], writer="node-b")
    assert not [k for k in b.rows if "/agent/planner" in k and "/claim/" not in k]


def test_two_writers_of_one_agent_cannot_both_write_one_index():
    a, b = fleet()
    agent(a, [], writer="node-a")
    arrive(a, b)
    on_a = agent(a, ["from a"], writer="node-a")
    on_b = agent(b, ["from b"], writer="node-b")
    on_a("hello from a")
    with pytest.raises(StaleWriter):
        on_b("hello from b")
    arrive(a, b)
    assert text(b, 0) == "hello from a"


def test_two_nodes_creating_one_session_agree_on_its_generation():
    a, b = fleet()
    m_a = MyceliumSessionManager("s1", agent=a, writer="node-a")
    # B's view has none of it, so B creates the session too — and, losing the claim, learns its decision.
    m_b = MyceliumSessionManager("s1", agent=b, writer="node-b")
    generation = m_a.repository._generation("s1")
    assert generation is not None and generation == m_b.repository._generation("s1")


def test_a_deleted_sessions_id_is_refused_by_name_not_reused():
    gw = FakeGateway()
    agent(gw, ["r1"], writer="node-a")("one")
    MyceliumSessionManager("s1", agent=gw, writer="node-a").repository.delete_session("s1")
    with pytest.raises(SessionException, match="not reused"):
        MyceliumSessionManager("s1", agent=gw, writer="node-a")


@pytest.mark.parametrize("writer", ["node-a", "node-b"])
def test_a_message_claimed_and_never_written_is_read_from_its_claim(writer):
    """Review finding 3 of 57e405d5: a writer that claimed and died blocks no one — the claim names its write."""
    gw = FakeGateway()
    first = agent(gw, ["r1", "r2"], writer="node-a")
    first("one")
    gw.fail_once.add(MSG.format(2))
    with pytest.raises(SessionException):
        first("two")  # message 2 claimed, its row not written — and then this writer is gone
    again = agent(gw, ["r3"], writer=writer)  # its restart, or a replacement on another host
    assert [b["text"] for m in again.messages for b in m["content"]] == ["one", "r1", "two"]
    again("three")
    # Message 2 is served from its claim's pending copy, never rewritten by a reader; 3 follows it.
    assert MSG.format(2) not in gw.rows and text(gw, 3) == "three"
    after = agent(gw, [], writer="node-c")
    assert [b["text"] for m in after.messages for b in m["content"]][:4] == ["one", "r1", "two", "three"]


def test_an_agent_claimed_and_never_written_is_read_from_its_claim():
    gw = FakeGateway()
    MyceliumSessionManager("s1", agent=gw, writer="pod-1")
    gw.fail_once.add("strands/s1/agent/planner/count")
    with pytest.raises(SessionException):
        agent(gw, [], writer="pod-1")  # its version 0 claimed; neither count nor row written
    again = agent(gw, ["r1"], writer="pod-2")
    again("one")
    assert text(gw, 0) == "one"


def test_a_swarm_resumed_behind_its_newer_state_cannot_write_over_it():
    """Review finding 2 of 57e405d5: a multi-agent state's updates are claimed by version."""
    from strands.multiagent import Swarm

    a, b = fleet()

    def swarm(gw, w, reply):
        c = Agent(name="collector", model=ScriptedModel([reply]), callback_handler=None)
        return Swarm([c], id="redistribution", session_manager=MyceliumSessionManager("s1", agent=gw, writer=w))

    swarm(a, "node-a", "first")("plan 1")
    arrive(a, b)
    swarm(a, "node-a", "second")("plan 2")
    key = "strands/s1/multi/redistribution"
    older = b.rows[key]
    with pytest.raises(StaleWriter):
        swarm(b, "node-b", "stale")("plan 3 from behind")  # B holds the older state, not its later claims
    assert b.rows[key] == older  # B wrote no state of its own over the swarm's
    assert json.loads(a.rows[key])["mycelium_version"] > json.loads(older)["mycelium_version"]


def test_a_swarm_created_elsewhere_and_not_arrived_is_incomplete_not_new():
    from strands.multiagent import Swarm

    a, b = fleet()
    collector = Agent(name="collector", model=ScriptedModel(["40 loaves"]), callback_handler=None)
    Swarm([collector], id="redistribution",
          session_manager=MyceliumSessionManager("s1", agent=a, writer="node-a"))("plan")
    arrive(a, b, keep=lambda k: "/multi/" not in k)
    late = Agent(name="collector", model=ScriptedModel(["x"]), callback_handler=None)
    with pytest.raises(IncompleteSession):
        Swarm([late], id="redistribution",
              session_manager=MyceliumSessionManager("s1", agent=b, writer="node-b"))


def test_without_claims_the_store_needs_no_consensus():
    class KvOnly(FakeGateway):
        def consistent_set(self, key, value):
            raise AssertionError("claims=False made a claim")

        def consistent_get(self, key):
            raise AssertionError("claims=False read a claim")

    gw = KvOnly()
    m = MyceliumSessionManager("s1", agent=gw, claims=False)
    Agent(agent_id="planner", model=ScriptedModel(["r1"]), callback_handler=None, session_manager=m)("one")
    assert text(gw, 1) == "r1"


# ── a reader never writes (the claims round's confirmation, N1) ─────────────


def test_a_reader_serving_a_claimed_version_writes_nothing_over_a_newer_one():
    """A write a reader makes from its own lagging view is a last-writer-wins write with a newer clock: it
    would bury whatever the claimant wrote since. A reader takes a claimed write from its pending copy and
    writes nothing."""
    from strands.types.session import Session, SessionType

    a, b = fleet()
    ra = MyceliumSessionRepository(a, writer="node-a")
    ra.create_session(Session(session_id="s1", session_type=SessionType.AGENT))
    record = SessionAgent(agent_id="planner", state={"v": 0}, conversation_manager_state={})
    ra.create_agent("s1", record)
    ra.read_agent("s1", "planner")
    arrive(a, b)
    record.state = {"v": 1}
    ra.update_agent("s1", record)
    # B holds version 1's claim and its pending copy (the tombstone after the row has not reached it), not
    # its row; version 2 is then written on A.
    claim = next(k for k in a.decided if k.endswith("/agent/planner/v/1"))
    token = a.decided[claim].decode().split("\n")[1]
    arrive(a, b, keep=lambda k: "/claim/" in k)
    b.rows[f"strands/s1/pending/{token}"] = a.rows[AGENT]
    record.state = {"v": 2}
    ra.update_agent("s1", record)
    before = list(b.writes)
    seen_on_b = MyceliumSessionRepository(b, writer="node-b").read_agent("s1", "planner")
    assert seen_on_b.state == {"v": 1}  # the newest version B can establish
    assert b.writes == before  # and nothing written for it
    assert json.loads(a.rows[AGENT])["state"] == {"v": 2}


def test_a_reader_serving_a_claimed_message_writes_nothing_over_its_redaction():
    a, b = fleet()
    m = MyceliumSessionManager("s1", agent=a, writer="node-a")
    talker = Agent(agent_id="planner", model=ScriptedModel(["your card is 4111"]), callback_handler=None,
                   session_manager=m)
    talker("what card is on file?")
    original = a.rows[MSG.format(1)]
    token = a.decided[next(k for k in a.decided if k.endswith("/msg/0000000001"))].decode().split("\n")[1]
    m.redact_latest_message({"role": "assistant", "content": [{"text": "[redacted]"}]}, talker)
    assert "redact_message" in a.rows[MSG.format(1)].decode() and '"[redacted]"' in a.rows[MSG.format(1)].decode()
    arrive(a, b, keep=lambda k: k != MSG.format(1))
    b.rows[f"strands/s1/pending/{token}"] = original  # the pending copy's tombstone not yet arrived
    before = list(b.writes)
    MyceliumSessionRepository(b, writer="node-b").list_messages("s1", "planner")
    assert b.writes == before  # no unredacted copy written back over the fleet's rows


# ── a writer's retry, and a read of an id no session has used (engineering review ER28) ─────


def test_a_versioned_write_whose_row_failed_is_retried_under_its_own_claim():
    """R5-02: the claim was decided and the row's write failed. Strands retries the update; the retry must be
    recognised as this writer's write, not fenced as another's — a fresh token on every attempt made the claim's
    decided value someone else's, so the writer fenced itself."""
    from strands.types.session import Session, SessionType

    gw = FakeGateway()
    repo = MyceliumSessionRepository(gw, writer="node-a")
    repo.create_session(Session(session_id="s1", session_type=SessionType.AGENT))
    record = SessionAgent(agent_id="planner", state={"v": 0}, conversation_manager_state={})
    repo.create_agent("s1", record)
    record.state = {"v": 1}
    gw.fail_once.add(AGENT)
    with pytest.raises(SessionException):
        repo.update_agent("s1", record)  # version 1 claimed; its row not written
    repo.update_agent("s1", record)      # the retry: the same write, under the same claim — not fenced
    # A retry rewrites only the pending copy its claim names (review round 2): readers serve version 1 from it.
    assert json.loads(gw.rows[AGENT])["mycelium_version"] == 0
    assert MyceliumSessionRepository(gw, writer="reader").read_agent("s1", "planner").state == {"v": 1}
    record.state = {"v": 2}
    repo.update_agent("s1", record)      # and the writer's next write moves the row on
    assert json.loads(gw.rows[AGENT])["mycelium_version"] == 2


def test_a_versioned_retry_under_a_lost_answer_is_the_same_write():
    """The other half of R5-02: the claim was decided and its answer lost (a timeout), so the writer does not know
    it holds it. The retry's claim is superseded by its own value and goes on."""
    from strands.types.session import Session, SessionType

    class LosesOneAnswer(FakeGateway):
        lose: str | None = None

        def consistent_set(self, key, value):
            super().consistent_set(key, value)
            if self.lose is not None and key.endswith(self.lose):
                self.lose = None
                raise httpx.ConnectError("the answer was lost")

    import httpx

    gw = LosesOneAnswer()
    repo = MyceliumSessionRepository(gw, writer="node-a")
    repo.create_session(Session(session_id="s1", session_type=SessionType.AGENT))
    record = SessionAgent(agent_id="planner", state={"v": 0}, conversation_manager_state={})
    repo.create_agent("s1", record)
    record.state = {"v": 1}
    gw.lose = "/agent/planner/v/1"
    with pytest.raises(SessionException, match="retry"):
        repo.update_agent("s1", record)
    repo.update_agent("s1", record)      # recognised: not fenced; version 1 is served from its pending copy
    assert MyceliumSessionRepository(gw, writer="reader").read_agent("s1", "planner").state == {"v": 1}


@pytest.mark.parametrize("read", [
    lambda r: r.read_agent("s1", "planner"),
    lambda r: r.read_message("s1", "planner", 0),
    lambda r: r.read_multi_agent("s1", "redistribution"),
], ids=["read_agent", "read_message", "read_multi_agent"])
def test_a_read_of_an_unused_id_claims_nothing_and_the_session_can_still_be_created(read):
    """R21 Strands read: a read used to establish the session's generation by consensus — a permanent claim — so a
    later `create_session` of the id was refused for good, as if the session had been deleted."""
    from strands.types.session import Session, SessionType

    class Counting(FakeGateway):
        proposals: list[str] = []

        def consistent_set(self, key, value):
            self.proposals.append(key)
            super().consistent_set(key, value)

    gw = Counting()
    gw.proposals = []
    repo = MyceliumSessionRepository(gw, writer="node-a")
    assert read(repo) is None
    assert gw.proposals == []  # a reader proposes nothing
    repo.create_session(Session(session_id="s1", session_type=SessionType.AGENT))
    assert repo._generation("s1") is not None


def test_list_messages_of_an_unused_id_claims_nothing():
    gw = FakeGateway()
    repo = MyceliumSessionRepository(gw, writer="node-a")
    with pytest.raises(IncompleteSession):
        repo.list_messages("s1", "planner")  # no count: as before, never an empty conversation
    assert gw.decided == {}


def test_a_read_needs_no_consensus_write_scope():
    """The sibling: under a token without `consensus:write` the read's claim was refused, and the read raised the
    non-transient refusal instead of answering absent."""
    import httpx

    class NoConsensusWrite(FakeGateway):
        def consistent_set(self, key, value):
            req = httpx.Request("POST", "http://gw/gateway/overlay/consistent/set")
            raise httpx.HTTPStatusError("403", request=req, response=httpx.Response(403, request=req, text="scope"))

    repo = MyceliumSessionRepository(NoConsensusWrite(), writer="reader")
    assert repo.read_agent("s1", "planner") is None


# ── review round 1 (ER28) ─────────────────────────────────────────────────────


def test_a_late_retry_does_not_bury_another_writers_newer_version():
    """The reviewer's case: A's claim of version 1 was decided and its row did not land; B served version 1 from
    A's pending copy and wrote version 2. A's retry of version 1 is recognised by its token — and, written, would
    put version 1 over B's version 2. A recognised retry is refused when the record has moved past it."""
    from strands.types.session import Session, SessionType

    a, b = fleet()
    ra = MyceliumSessionRepository(a, writer="node-a")
    ra.create_session(Session(session_id="s1", session_type=SessionType.AGENT))
    rec = SessionAgent(agent_id="planner", state={"v": 0}, conversation_manager_state={})
    ra.create_agent("s1", rec)
    rec.state = {"v": 1}
    a.fail_once.add(AGENT)
    with pytest.raises(SessionException):
        ra.update_agent("s1", rec)          # A holds the claim of v1; its row did not land
    arrive(a, b)
    rb = MyceliumSessionRepository(b, writer="node-b")
    got = rb.read_agent("s1", "planner")    # B serves v1 from A's pending copy
    assert got.state == {"v": 1}
    got.state = {"v": 2, "by": "b"}
    rb.update_agent("s1", got)              # B writes v2
    assert json.loads(b.rows[AGENT])["mycelium_version"] == 2
    arrive(b, a)                            # B's row reaches A
    n = len(a.writes)
    ra.update_agent("s1", rec)              # A's late retry of v1: its own pending copy only (round 2)
    assert AGENT not in a.writes[n:]
    fresh = MyceliumSessionRepository(a, writer="reader")
    assert fresh.read_agent("s1", "planner").state == {"v": 2, "by": "b"}
    rec.state = {"v": 3}
    with pytest.raises(StaleWriter):        # A's next write claims v2, which is B's: fenced
        ra.update_agent("s1", rec)


def test_a_late_retry_writes_nothing_when_only_the_next_claim_has_arrived():
    """The same, with B's version 2 claim on A but not its row: the claim alone says the record moved on."""
    from strands.types.session import Session, SessionType

    a, b = fleet()
    ra = MyceliumSessionRepository(a, writer="node-a")
    ra.create_session(Session(session_id="s1", session_type=SessionType.AGENT))
    rec = SessionAgent(agent_id="planner", state={"v": 0}, conversation_manager_state={})
    ra.create_agent("s1", rec)
    rec.state = {"v": 1}
    a.fail_once.add(AGENT)
    with pytest.raises(SessionException):
        ra.update_agent("s1", rec)
    arrive(a, b)
    rb = MyceliumSessionRepository(b, writer="node-b")
    got = rb.read_agent("s1", "planner")
    got.state = {"v": 2}
    rb.update_agent("s1", got)
    arrive(b, a, keep=lambda k: "/claim/" in k)  # the v2 claim, not B's row (nor its pending copy, removed)
    # update_agent reads first, and a claim with neither row nor pending copy here is incomplete: either answer
    # refuses, and neither writes (a pin: it held before review round 1 too).
    with pytest.raises((StaleWriter, IncompleteSession)):
        ra.update_agent("s1", rec)
    assert json.loads(a.rows[AGENT])["mycelium_version"] == 0  # A wrote nothing over it


def test_a_read_whose_view_has_claims_but_not_the_session_claim_is_incomplete():
    """A read that looks the generation up and finds none, while claims under some generation have arrived, has a
    view missing the session's claim: the rows here may be older than what those claims name. It says so
    (IncompleteSession, retriable) instead of answering short."""
    a, b = fleet()
    agent(a, ["r1"], writer="node-a")("one")
    agent(a, ["r2"], writer="node-a")("two")
    arrive(a, b, keep=lambda k: not k.endswith("/claim/session"))
    repo = MyceliumSessionRepository(b, writer="reader")
    with pytest.raises(IncompleteSession):
        repo.read_agent("s1", "planner")
    with pytest.raises(IncompleteSession):
        repo.list_messages("s1", "planner")


# ── review round 2 (ER28): a recognised retry writes only its own pending copy ───────────────────


def test_a_late_retry_on_a_view_behind_does_not_bury_the_newer_version():
    """Round 1's case with A retrying before B's claim of v2 and its row reach A's node (gossip lag). A check on
    A's own view passes; A's row, the later clock, then wins last-writer-wins everywhere and B's v2 is lost. A
    recognised retry now rewrites only the pending copy its claim names, never the shared row."""
    from strands.types.session import Session, SessionType

    a, b = fleet()
    ra = MyceliumSessionRepository(a, writer="node-a")
    ra.create_session(Session(session_id="s1", session_type=SessionType.AGENT))
    rec = SessionAgent(agent_id="planner", state={"v": 0}, conversation_manager_state={})
    ra.create_agent("s1", rec)
    rec.state = {"v": 1}
    a.fail_once.add(AGENT)
    with pytest.raises(SessionException):
        ra.update_agent("s1", rec)
    arrive(a, b)
    rb = MyceliumSessionRepository(b, writer="node-b")
    got = rb.read_agent("s1", "planner")
    got.state = {"v": 2, "by": "b"}
    rb.update_agent("s1", got)                 # B: claim v2, row v2, pending removed — none of it at A yet
    n = len(a.writes)
    try:
        ra.update_agent("s1", rec)             # A's retry, from a view that has not seen B's v2
    except (StaleWriter, IncompleteSession):
        pass
    assert AGENT not in a.writes[n:], "the retry wrote the shared row"
    arrive(b, a, keep=lambda k: k != AGENT)    # gossip settles
    if AGENT in a.writes[n:]:
        b.rows[AGENT] = a.rows[AGENT]          # (what LWW would do with A's later clock)
    fresh = MyceliumSessionRepository(b, writer="reader")
    assert fresh.read_agent("s1", "planner").state == {"v": 2, "by": "b"}


def test_a_late_message_retry_does_not_bury_a_redaction_made_from_its_pending_copy():
    """The same rule for a message index (a sibling found in round 2): B serves A's claimed message from its
    pending copy and redacts it (`update_message` writes the row); A's held retry wrote its unredacted row over the
    redaction. It now rewrites only its pending copy."""
    a, b = fleet()
    m = MyceliumSessionManager("s1", agent=a, writer="node-a")
    talker = Agent(agent_id="planner", model=ScriptedModel(["r1", "card 4111"]), callback_handler=None,
                   session_manager=m)
    talker("one")
    a.fail_once.add(MSG.format(2))
    with pytest.raises(SessionException):
        talker("what card?")                   # message 2 claimed, its row not written; held for a retry
    arrive(a, b)
    rb = MyceliumSessionRepository(b, writer="node-b")
    served = rb.read_message("s1", "planner", 2)
    assert served is not None
    served.message = {"role": "user", "content": [{"text": "[redacted]"}]}
    rb.update_message("s1", "planner", served)  # B's redaction lands as the row
    arrive(b, a)
    n = len(a.writes)
    m.repository._write_held("s1", "planner")  # A's held retry of message 2
    assert MSG.format(2) not in a.writes[n:], "the retry wrote the shared row over the redaction"
    assert "[redacted]" in a.rows[MSG.format(2)].decode()


# ── review round 3 (ER28): pending copies a version's retry leaves ─────────────────────────────

from strands.types.content import Message  # noqa: E402
from strands.types.session import Session, SessionMessage, SessionType  # noqa: E402


def _r3_setup():
    decided: dict[str, bytes] = {}
    a, b = FakeGateway(decided=decided), FakeGateway(decided=decided)
    ra = MyceliumSessionRepository(a, writer="node-a")
    ra.create_session(Session(session_id="s1", session_type=SessionType.AGENT))
    rec = SessionAgent(agent_id="planner", state={"v": 0}, conversation_manager_state={})
    ra.create_agent("s1", rec)
    return a, b, ra, rec


def _pendings(gw):
    return sorted(k for k in gw.rows if "/pending/" in k)


def _msg(text, i=0):
    return SessionMessage(message=Message(role="user", content=[{"text": text}]), message_id=i)


def test_the_next_write_removes_the_pending_copies_its_earlier_retries_left():
    a, _b, ra, rec = _r3_setup()
    for v in range(1, 6):
        rec.state = {"v": v}
        a.fail_once.add(AGENT)
        with pytest.raises(SessionException):
            ra.update_agent("s1", rec)
        ra.update_agent("s1", rec)      # recognised retry: pending only
    rec.state = {"v": 99}
    ra.update_agent("s1", rec)          # an ordinary write moves the row on
    fresh = MyceliumSessionRepository(a, writer="r")
    assert fresh.read_agent("s1", "planner").state == {"v": 99}
    assert len(_pendings(a)) == 0, f"{len(_pendings(a))} pending copies remain after the row moved on"


def test_every_reader_serves_a_retried_message_and_version_on_another_node():
    a, b, ra, rec = _r3_setup()
    a.fail_once.add(MSG.format(0))
    with pytest.raises(SessionException):
        ra.create_message("s1", "planner", _msg("hello"))
    ra.create_message("s1", "planner", _msg("next", 1))   # re-sends 0 (retry, pending only), then 1
    assert MSG.format(0) not in a.rows
    arrive(a, b)
    rb = MyceliumSessionRepository(b, writer="r")
    assert rb.read_message("s1", "planner", 0).message["content"][0]["text"] == "hello"
    assert [m.message["content"][0]["text"] for m in rb.list_messages("s1", "planner")] == ["hello", "next"]
    assert rb.read_agent("s1", "planner").state == {"v": 0}


def test_a_redaction_after_the_retry_wins_and_survives_on_both_nodes():
    a, b, ra, rec = _r3_setup()
    a.fail_once.add(MSG.format(0))
    with pytest.raises(SessionException):
        ra.create_message("s1", "planner", _msg("secret"))
    ra.create_message("s1", "planner", _msg("next", 1))   # retry of 0: pending only
    arrive(a, b)
    rb = MyceliumSessionRepository(b, writer="node-b")
    rb.update_message("s1", "planner", _msg("[redacted]"))
    arrive(b, a)
    for gw in (a, b):
        r = MyceliumSessionRepository(gw, writer="r")
        assert r.read_message("s1", "planner", 0).message["content"][0]["text"] == "[redacted]"
        assert r.list_messages("s1", "planner")[0].message["content"][0]["text"] == "[redacted]"
    # The unredacted copy is still stored, readable by any member through the raw KV until delete_session — stated
    # in the README (pre-existing; a retried message's pending copy is the message, so it is not removed).
    assert [k for k in _pendings(a) if b"secret" in a.rows[k]]


def test_delete_session_removes_lingering_pending_copies():
    a, _b, ra, rec = _r3_setup()
    rec.state = {"v": 1}
    a.fail_once.add(AGENT)
    with pytest.raises(SessionException):
        ra.update_agent("s1", rec)
    ra.update_agent("s1", rec)
    assert _pendings(a)
    ra.delete_session("s1")
    assert _pendings(a) == []
