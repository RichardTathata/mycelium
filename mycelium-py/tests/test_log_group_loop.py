"""The loop that keeps a log group's worker going, run as the README and ``subscribe_log_group`` print it."""
import asyncio
import contextlib
import inspect
import re
import textwrap
from pathlib import Path

import httpx
import pytest

from mycelium import MyceliumAgent

README = (Path(__file__).parent.parent / "README.md").read_text()
LOOP = re.search(r"#### `subscribe_log_group.*?```python\n(.*?)```", README, re.S)[1]


class Enough(Exception):
    pass


def entry(hlc: int) -> bytes:
    return b'data: {"hlc": %d, "value_b64": "eA=="}\n\n' % hlc


OPEN = b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ntransfer-encoding: chunked\r\n\r\n"


def chunk(data: bytes) -> bytes:
    return b"%x\r\n%s\r\n" % (len(data), data)


async def run(answers: list, process) -> tuple[int, int]:
    """The loop against a gateway that gives each request the next of ``answers``: how many it asked for, and how often it paused."""
    asked = paused = 0

    async def serve(reader, writer):
        nonlocal asked
        await reader.readuntil(b"\r\n\r\n")
        writer.write(answers[min(asked, len(answers) - 1)])
        asked += 1
        await writer.drain()
        writer.close()

    class Pause:
        @staticmethod
        async def sleep(_seconds):
            nonlocal paused
            paused += 1
            if paused == len(answers):
                raise Enough

    server = await asyncio.start_server(serve, "127.0.0.1", 0)
    async with server:
        agent = MyceliumAgent("127.0.0.1", server.sockets[0].getsockname()[1])
        scope = {"agent": agent, "process": process, "httpx": httpx, "contextlib": contextlib, "asyncio": Pause}
        exec("async def loop():\n" + textwrap.indent(LOOP, "    "), scope)
        try:
            await asyncio.wait_for(scope["loop"](), 20)
        except Enough:
            pass
        finally:
            run.asked = asked
    return asked, paused


def test_it_subscribes_again_after_an_end_and_after_a_connection_that_failed():
    seen = []
    ended = OPEN + chunk(entry(1)) + b"0\r\n\r\n"
    cut = OPEN + chunk(entry(2))  # no last chunk: the connection fails
    assert asyncio.run(run([ended, cut, ended], lambda e: seen.append(e.hlc))) == (3, 3)
    assert seen == [1, 2, 1]


def test_a_refusal_leaves_the_loop():
    refused = b"HTTP/1.1 401 Unauthorized\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"
    with pytest.raises(httpx.HTTPStatusError):
        asyncio.run(run([refused, refused], lambda e: None))
    assert run.asked == 1


def test_a_media_type_in_another_case_is_the_stream():
    seen = []
    capitals = (OPEN + chunk(entry(1)) + b"0\r\n\r\n").replace(b"text/event-stream", b"Text/Event-Stream; charset=utf-8")
    assert asyncio.run(run([capitals], lambda e: seen.append(e.hlc))) == (1, 1)
    assert seen == [1]


def test_a_page_in_place_of_the_stream_leaves_the_loop():
    page = b"HTTP/1.1 200 OK\r\ncontent-type: text/html\r\ncontent-length: 5\r\nconnection: close\r\n\r\nlogin"
    with pytest.raises(RuntimeError, match="text/html"):
        asyncio.run(run([page, page], lambda e: None))
    assert run.asked == 1


@pytest.mark.parametrize("error", [ValueError("no"), httpx.ConnectError("the handler's own request")])
def test_the_handlers_error_leaves_the_loop(error):
    def process(_entry):
        raise error

    with pytest.raises(type(error)):
        asyncio.run(run([OPEN + chunk(entry(1)) + b"0\r\n\r\n"] * 2, process))
    assert run.asked == 1


def test_the_docstring_prints_the_same_loop():
    assert LOOP.strip() in inspect.getdoc(MyceliumAgent.subscribe_log_group).replace("\n    ", "\n")
