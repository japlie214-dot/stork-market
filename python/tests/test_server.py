import json
import threading
import time

import pytest

from rustbar_edgar import registry
from rustbar_edgar.errors import not_found
from rustbar_edgar.registry import Param, method
from rustbar_edgar.server import Server

release = threading.Event()
stopped = threading.Event()


@pytest.fixture(autouse=True)
def toys(monkeypatch):
    monkeypatch.setattr(registry, "REGISTRY", dict(registry.REGISTRY))
    release.clear()
    stopped.clear()

    @method("fast", title="Fast", params=[Param("text")], cache=0)
    def fast(ctx, text):
        return {"text": text}

    @method("slow", title="Slow", cache=0)
    def slow(ctx):
        ctx.progress(1, 2, "first")
        try:
            while not release.wait(0.01):
                ctx.check()
        finally:
            stopped.set()
        ctx.progress(2, 2, "second")
        return {"done": True}

    @method("fail", title="Fail", params=[Param("how")], cache=0)
    def fail(ctx, how):
        if how == "missing":
            raise not_found("no such thing")
        if how == "exit":
            raise SystemExit(3)
        raise KeyError("boom")

    @method("odd", title="Odd", cache=0)
    def odd(ctx):
        return {"nan": float("nan"), "surrogate": "\ud800", "line": "a\u2028b\nc"}


class Client:
    def __init__(self, **options):
        self.lines: list[bytes] = []
        self.arrived = threading.Condition()
        self.server = Server(self._write, **options)

    def _write(self, line):
        with self.arrived:
            self.lines.append(line)
            self.arrived.notify_all()

    def send(self, **request):
        self.server.handle(json.dumps(request).encode())

    def messages(self):
        with self.arrived:
            return [json.loads(line) for line in self.lines]

    def wait(self, predicate, seconds=10):
        deadline = time.monotonic() + seconds
        while time.monotonic() < deadline:
            for message in self.messages():
                if predicate(message):
                    return message
            with self.arrived:
                self.arrived.wait(0.05)
        raise AssertionError(f"not received; got {self.messages()}")

    def answer(self, identifier):
        return self.wait(lambda m: m["id"] == identifier and "ok" in m)


def test_requests_run_concurrently_and_answer_out_of_order():
    client = Client()
    client.send(id=1, method="slow")
    client.send(id=2, method="fast", params={"text": "hi"})
    assert client.answer(2) == {"id": 2, "ok": True, "result": {"text": "hi"}}
    assert not any(m["id"] == 1 and "ok" in m for m in client.messages())
    release.set()
    assert client.answer(1)["result"] == {"done": True}
    progress = [m for m in client.messages() if m.get("event") == "progress"]
    assert progress == [
        {"id": 1, "event": "progress", "done": 1, "total": 2, "note": "first"},
        {"id": 1, "event": "progress", "done": 2, "total": 2, "note": "second"},
    ]


def test_cancel_answers_at_once_and_stops_the_work():
    client = Client()
    client.send(id="a", method="slow")
    client.wait(lambda m: m.get("event") == "progress")
    client.send(id="a", cancel=True)
    assert client.answer("a")["error"] == {"kind": "internal", "message": "cancelled"}
    assert stopped.wait(10)
    time.sleep(0.05)
    assert [m for m in client.messages() if "ok" in m] == [client.answer("a")]
    client.send(id="a", cancel=True)  # already gone: ignored
    client.send(id="a", method="fast")  # and the id is free again
    client.wait(lambda m: m.get("ok") is True)


def test_cancelling_a_queued_request_never_runs_it():
    client = Client(workers=1)
    client.send(id=1, method="slow")
    client.wait(lambda m: m.get("event") == "progress")
    client.send(id=2, method="fail", params={"how": "missing"})
    client.send(id=2, cancel=True)
    release.set()
    assert client.answer(1)["ok"]
    assert client.answer(2)["error"]["message"] == "cancelled"
    client.server.drain(5)
    assert len([m for m in client.messages() if m["id"] == 2]) == 1


def test_error_kinds():
    client = Client()
    client.send(id=1, method="fail", params={"how": "missing"})
    client.send(id=2, method="fail", params={"how": "crash"})
    client.send(id=3, method="nope")
    client.send(id=4, method="fail", params={"bad": 1})
    client.send(id=5, method="fail", params={"how": "exit"})
    assert client.answer(1)["error"] == {"kind": "not_found", "message": "no such thing"}
    assert client.answer(2)["error"]["kind"] == "internal"
    assert client.answer(3)["error"]["kind"] == "bad_request"
    assert client.answer(4)["error"]["kind"] == "bad_request"
    assert client.answer(5)["error"]["kind"] == "internal"


@pytest.mark.parametrize(
    "line",
    [
        b"not json",
        b"[1,2]",
        b'"text"',
        b'{"method":"fast"}',
        b'{"id":true,"method":"fast"}',
        b'{"id":{},"method":"fast"}',
        b"\xff\xfe{}",
        b"[" * 100_000,
        b'{"id":1,"method":"fast","params":"' + b"x" * (2 << 20) + b'"}',
    ],
)
def test_hostile_lines_are_refused_and_the_server_lives(line):
    client = Client()
    client.server.handle(line)
    assert client.answer(None)["error"]["kind"] == "bad_request"
    client.send(id=1, method="fast")
    assert client.answer(1)["ok"]


def test_blank_lines_missing_methods_and_reused_ids():
    client = Client()
    client.server.handle(b"  \r\n")
    assert client.messages() == []
    client.send(id=9)
    assert client.answer(9)["error"]["kind"] == "bad_request"
    client.send(id=1, method="slow")
    client.send(id=1, method="fast")
    assert client.answer(None)["error"]["message"] == "id 1 is already in use"
    release.set()
    assert client.answer(1)["ok"]


def test_one_answer_is_one_line_of_valid_json():
    client = Client()
    client.send(id=1, method="odd")
    result = client.answer(1)["result"]
    assert result == {"nan": None, "surrogate": "?", "line": "a\u2028b\nc"}
    assert client.lines[0].count(b"\n") == 1


def test_requests_wait_for_the_warm_up_but_hello_does_not():
    ready = threading.Event()
    client = Client(ready=ready)
    client.send(id=1, method="fast")
    client.send(id=2, method="hello")
    assert client.answer(2)["result"]["protocol"] == 1
    assert not any(m["id"] == 1 for m in client.messages())
    ready.set()
    assert client.answer(1)["ok"]


def test_end_of_input_waits_briefly_then_gives_up():
    client = Client()
    started = time.monotonic()
    client.server.serve([b'{"id":1,"method":"slow"}\n'], grace=0.2)
    assert time.monotonic() - started < 5
    assert stopped.wait(10)
    assert not any("ok" in m for m in client.messages())
