"""``call_typed``'s node-free edges (the engineering review's §9 low batch, R25/R26). No node needed.

* **The first span that parses.** A skill's output is prose around JSON, and prose has braces of its own: a
  ``{name}`` placeholder, a set written ``{a, b}``. The scanner returned the first balanced ``{…}``, so a model that
  said "fill in {name}" before its answer failed validation on ``{name}`` every attempt. It now returns the first
  ``{…}`` span that parses as a JSON object.
* **The context is strings.** The gateway reads ``context`` as ``HashMap<String, String>``
  (``src/agent/http/llm_bridge.rs``, ``LlmCallBody``): a non-string value is refused. ``call_typed`` said
  ``dict[str, Any]``; it says ``dict[str, str]``, as ``PromptSkillClient.call`` does.
"""

from __future__ import annotations

import asyncio

import pytest

from mycelium import TypedCallError, call_typed
from mycelium.prompt_skill import PromptSkillClient
from mycelium.typed import _extract_json_object


def test_a_placeholder_in_prose_before_the_object_is_passed_over() -> None:
    text = 'Fill in {name} for each lot. Here it is: {"produce": "pears", "kilos": 4}'
    assert _extract_json_object(text) == '{"produce": "pears", "kilos": 4}'


def test_a_set_in_prose_before_the_object_is_passed_over() -> None:
    text = 'Options were {a, b}; I chose {"choice": "a"} — done.'
    assert _extract_json_object(text) == '{"choice": "a"}'


def test_braces_inside_the_object_strings_do_not_end_it() -> None:
    text = 'noise {"a": {"b": "}{"}, "c": 2} more'
    assert _extract_json_object(text) == '{"a": {"b": "}{"}, "c": 2}'


def test_the_first_object_wins_and_prose_alone_is_none() -> None:
    assert _extract_json_object('echo: {"a": 1} then {"b": 2}') == '{"a": 1}'
    assert _extract_json_object("just prose, {no json} here") is None
    assert _extract_json_object("unbalanced { forever") is None


def test_call_typed_validates_the_object_after_a_placeholder() -> None:
    pydantic = pytest.importorskip("pydantic")

    class Lot(pydantic.BaseModel):
        produce: str
        kilos: int

    class _Client:
        async def call(self, ns, name, input, context=None, timeout_ms=30_000):
            return {"output": 'Use {name} as the key. {"produce": "pears", "kilos": 4}'}

    lot = asyncio.run(call_typed(_Client(), "llm", "m", "x", Lot, retries=0))
    assert (lot.produce, lot.kilos) == ("pears", 4)

def test_call_typed_context_is_typed_as_the_gateway_reads_it() -> None:
    # Both verbs that send a skill context say what the gateway accepts: string values.
    assert call_typed.__annotations__["context"] == "Optional[dict[str, str]]"
    assert PromptSkillClient.call.__annotations__["context"] == "Optional[dict[str, str]]"


# ── #898's review ────────────────────────────────────────────────────────────

def _lot_model():
    pydantic = pytest.importorskip("pydantic")

    class Lot(pydantic.BaseModel):
        produce: str
        kilos: int

    return Lot


def _answering(output: str):
    class _Client:
        async def call(self, ns, name, input, context=None, timeout_ms=30_000):
            return {"output": output}

    return _Client()


def test_nothing_inside_a_failed_candidate_is_returned() -> None:
    # A malformed answer (a trailing comma) is not a reason to accept the object nested in it.
    text = '{"produce": "pears", "kilos": 4, "alt": {"produce": "apples", "kilos": 9},}'
    assert _extract_json_object(text) is None
    with pytest.raises(TypedCallError):
        asyncio.run(call_typed(_answering(text), "llm", "m", "x", _lot_model(), retries=0))


def test_a_placeholder_is_still_passed_over_and_a_later_object_found() -> None:
    text = 'bad {"a": 1,} then {name} then {"b": 2}'
    assert _extract_json_object(text) == '{"b": 2}'


def test_the_scan_is_linear() -> None:
    import time
    text = ('{"a":[' + "1," * 2000) * 800  # 3.2 MB of unclosed objects
    t = time.monotonic()
    assert _extract_json_object(text) is None
    assert time.monotonic() - t < 2.0, "the scan re-read the text per brace"


def test_nesting_too_deep_to_decode_is_a_failed_attempt_not_an_escape() -> None:
    for text in ('{"a":' * 100000, '{"a":' * 100000 + "1" + "}" * 100000):
        with pytest.raises(TypedCallError):
            asyncio.run(call_typed(_answering(text), "llm", "m", "x", _lot_model(), retries=1))


def test_nothing_after_an_unclosed_brace_is_the_answer() -> None:
    # #898's re-review: a truncated answer is not a reason to accept the object nested in it.
    text = '{"produce": "pears", "kilos": 4, "alt": {"produce": "apples", "kilos": 9}'
    assert _extract_json_object(text) is None
    with pytest.raises(TypedCallError):
        asyncio.run(call_typed(_answering(text), "llm", "m", "x", _lot_model(), retries=0))
