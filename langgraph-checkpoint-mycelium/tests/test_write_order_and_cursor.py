"""
Pending writes come back in LangGraph's own order, and `list`'s cursor pages the order it scans (engineering review
ER28: R5-01 and R21 checkpoint cursor). No node: the gateway is in memory.

- **The writes' order is the reference saver's.** LangGraph applies a super-step's writes in
  `writes_sort_key(task_path, task_id, idx)` order (`langgraph.checkpoint.base`), and its `InMemorySaver` returns
  `pending_writes` in that order (`_ordered_writes`). This saver sorted by `(task_id, idx)` and never read the
  `task_path` it stores, so where two tasks' ids and paths order differently an order-sensitive reducer rebuilt a
  different value from the one the run produced.
- **The cursor compares the key the scan sorts by.** `list` scans the KV keys `ckpt/{thread}/{ns}/{id}` in descending
  order, and its `before` cursor compared only the checkpoint id. Listing a thread across namespaces, a page that
  ended in one namespace skipped every checkpoint of the next whose id was newer than the cursor's.
"""

from __future__ import annotations

import pytest

from langgraph.checkpoint.base import empty_checkpoint
from langgraph.checkpoint.base.id import uuid6
from langgraph.checkpoint.memory import InMemorySaver

from langgraph_checkpoint_mycelium.saver import CKPT_PREFIX, _seg

from test_alist_async import FakeSaver, cid, make_store
from test_incomplete import world  # noqa: F401  (the in-memory gateway fixture)


def _checkpoint(saver, thread: str):
    cp = empty_checkpoint()
    cp["id"] = str(uuid6())
    return saver.put({"configurable": {"thread_id": thread, "checkpoint_ns": ""}}, cp, {"source": "loop", "step": 1, "parents": {}}, {})


# Task ids and task paths that order differently: by id, "a-task" first; by path (what LangGraph applies), "z-task".
WRITES = [
    ("a-task", "~__pregel_pull, 0000000002", [("messages", "second by path"), ("other", "second, idx 1")]),
    ("z-task", "~__pregel_pull, 0000000001", [("messages", "path 1, id z")]),
    ("m-task", "~__pregel_pull, 0000000001", [("messages", "path 1, id m")]),
]


def _write_all(saver, cfg) -> None:
    for task_id, task_path, writes in WRITES:
        saver.put_writes(cfg, writes, task_id=task_id, task_path=task_path)


def test_pending_writes_are_in_the_reference_savers_order(world):  # noqa: F811
    _gw, saver = world
    cfg = _checkpoint(saver, "t-order")
    _write_all(saver, cfg)
    ref = InMemorySaver()
    ref_cfg = _checkpoint(ref, "t-order")
    _write_all(ref, ref_cfg)

    expected = [(t, c, v) for t, c, v in ref.get_tuple(ref_cfg).pending_writes]
    assert [w[2] for w in expected] == ["path 1, id m", "path 1, id z", "second by path", "second, idx 1"]
    assert [tuple(w) for w in saver.get_tuple(cfg).pending_writes] == expected


async def test_the_async_reader_orders_them_the_same(world):  # noqa: F811
    _gw, saver = world
    cfg = _checkpoint(saver, "t-order-async")
    _write_all(saver, cfg)
    got = (await saver.aget_tuple(cfg)).pending_writes
    assert [w[2] for w in got] == ["path 1, id m", "path 1, id z", "second by path", "second, idx 1"]


def test_a_row_with_no_task_path_sorts_as_the_empty_path(world):  # noqa: F811
    """A row written without one (`task_path` defaults to "") sorts first, as the reference saver's does."""
    _gw, saver = world
    cfg = _checkpoint(saver, "t-no-path")
    saver.put_writes(cfg, [("messages", "with a path")], task_id="a-task", task_path="~p, 0000000001")
    saver.put_writes(cfg, [("messages", "no path")], task_id="z-task")
    assert [w[2] for w in saver.get_tuple(cfg).pending_writes] == ["no path", "with a path"]


def _pages(saver: FakeSaver, config, limit: int) -> list[tuple[str, str, str]]:
    seen: list[tuple[str, str, str]] = []
    before = None
    while True:
        page = [r[:3] for r in saver._list_rows(config, None, before, limit)]
        if not page:
            return seen
        seen.extend(page)
        thread, ns, cid = page[-1]
        before = {"configurable": {"thread_id": thread, "checkpoint_ns": ns, "checkpoint_id": cid}}


def newer_later_store() -> dict[str, bytes]:
    """Stores where the scan reaches the newer checkpoints *after* the older: the descending key order puts `sub`
    before the root namespace (`__root__`), and thread `t-x` before `t-w`, while the ids run the other way."""
    import json

    rows = make_store()

    def put(thread: str, ns: str, n: int) -> None:
        key = f"{CKPT_PREFIX}/{_seg(thread)}/{_seg(ns)}/{_seg(cid(n))}"
        rows[key] = json.dumps({"blob": f"b-{thread}-{ns}-{n}", "channels": {}, "metadata": {}, "parent": None}).encode()

    for n in range(3):
        put("t-x", "sub", 40 + n)
    for n in range(4):
        put("t-x", "", 50 + n)
    for n in range(2):
        put("t-w", "", 70 + n)
    return rows


@pytest.mark.parametrize("config", [
    {"configurable": {"thread_id": "t-x"}},  # one thread, both namespaces: the scan meets `sub`'s older ids first
    {"configurable": {"thread_id": "t-a"}},  # the control: the scan meets the newer namespace first
    None,                                     # every thread: `t-w`'s newer ids come after `t-x`'s
], ids=["newer-namespace-scanned-later", "newer-namespace-scanned-first", "all-threads"])
@pytest.mark.parametrize("limit", [1, 2, 4])
def test_paging_with_before_visits_every_row_once(config, limit):
    saver = FakeSaver(newer_later_store())
    everything = [r[:3] for r in saver._list_rows(config, None, None, None)]
    assert len(everything) == len(set(everything))
    assert _pages(saver, config, limit) == everything


@pytest.mark.parametrize("limit", [1, 3])
async def test_async_paging_with_before_visits_every_row_once(limit):
    saver = FakeSaver(newer_later_store())
    config = {"configurable": {"thread_id": "t-x"}}
    everything = [r[:3] for r in saver._list_rows(config, None, None, None)]
    seen: list[tuple[str, str, str]] = []
    before = None
    while True:
        page = [r[:3] async for r in saver._alist_rows(config, None, before, limit)]
        if not page:
            break
        seen.extend(page)
        thread, ns, cid = page[-1]
        before = {"configurable": {"thread_id": thread, "checkpoint_ns": ns, "checkpoint_id": cid}}
    assert seen == everything


def test_a_cursor_naming_only_a_checkpoint_id_still_compares_ids():
    """A `before` with no thread (not one this saver hands out) keeps the id comparison it always had."""
    saver = FakeSaver(make_store())
    config = {"configurable": {"thread_id": "t-a", "checkpoint_ns": ""}}
    rows = [r[:3] for r in saver._list_rows(config, None, None, None)]
    cut = rows[2][2]
    after = [r[:3] for r in saver._list_rows(config, None, {"configurable": {"checkpoint_id": cut}}, None)]
    assert after == [r for r in rows if r[2] < cut]


# ── review round 1 (ER28): a cursor from outside the listed group compares ids, as the reference saver ──────


def test_a_before_naming_no_namespace_compares_ids_in_a_subgraph_listing():
    """LangGraph's `get_state_history(subgraph_config, before={thread_id, checkpoint_id})`: the reference compares
    ids. Read as the key `ckpt/t-x/__root__/…`, the cursor sorted below every `sub` key and the listing came back
    empty."""
    saver = FakeSaver(newer_later_store())
    config = {"configurable": {"thread_id": "t-x", "checkpoint_ns": "sub"}}
    before = {"configurable": {"thread_id": "t-x", "checkpoint_id": cid(42)}}
    assert [r[2] for r in saver._list_rows(config, None, before, None)] == [cid(41), cid(40)]


def test_a_before_from_another_thread_compares_ids():
    saver = FakeSaver(newer_later_store())
    config = {"configurable": {"thread_id": "t-x", "checkpoint_ns": ""}}
    before = {"configurable": {"thread_id": "t-w", "checkpoint_ns": "", "checkpoint_id": cid(52)}}
    assert [r[2] for r in saver._list_rows(config, None, before, None)] == [cid(51), cid(50)]


def test_a_before_from_another_namespace_than_the_listed_one_compares_ids():
    saver = FakeSaver(newer_later_store())
    config = {"configurable": {"thread_id": "t-x", "checkpoint_ns": ""}}
    before = {"configurable": {"thread_id": "t-x", "checkpoint_ns": "sub", "checkpoint_id": cid(52)}}
    assert [r[2] for r in saver._list_rows(config, None, before, None)] == [cid(51), cid(50)]

