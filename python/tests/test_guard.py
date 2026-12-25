"""Pace, cool-down and the identity rule, over a stand-in network."""

import time
from email.utils import formatdate

import httpx2
import pytest

from rustbar_edgar import env, guard
from rustbar_edgar.errors import ServiceError

REAL_PACE = guard._pace
REAL_ALLOWED = guard.documents_allowed


@pytest.fixture(autouse=True)
def folder(tmp_path, monkeypatch):
    monkeypatch.setenv("RUSTBAR_EDGAR_DIR", str(tmp_path))
    guard.reset()
    return tmp_path


def ask(url="https://data.sec.gov/x", status=200, body=b"{}"):
    sent = []

    def send():
        sent.append(url)
        return httpx2.Response(status, content=body)

    guard.through(httpx2.Request("GET", url), send)
    return sent


def refused(*args, **kwargs) -> ServiceError:
    with pytest.raises(ServiceError) as error:
        ask(*args, **kwargs)
    return error.value


def clock(monkeypatch, start=1_000_000.0):
    now = [start]
    monkeypatch.setattr(guard.time, "time", lambda: now[0])
    monkeypatch.setattr(guard.time, "sleep", lambda s: now.__setitem__(0, now[0] + s))
    return now


def test_a_refusal_cools_the_host_down_and_doubles(monkeypatch):
    now = clock(monkeypatch)
    first = refused(status=429)
    assert (first.kind, first.retry_after) == ("rate_limited", 600)
    during = refused()
    assert during.kind == "rate_limited" and 0 < during.retry_after <= 601
    assert ask("https://www.example.com/x")  # not SEC: untouched
    now[0] += 601
    assert refused(status=403, body=b"Request Rate Threshold Exceeded").retry_after == 1200
    now[0] += 1201
    assert ask()  # answered: the doubling ends
    assert refused(status=429).retry_after == 600


def test_the_cool_down_is_per_host_and_outlives_the_process(monkeypatch, folder):
    clock(monkeypatch)
    refused(status=429)
    assert "data.sec.gov" in (folder / "sec-cooldown.json").read_text()
    assert ask("https://www.sec.gov/y")


def test_nothing_is_sent_while_cooling():
    refused(status=429)
    sent = []
    with pytest.raises(ServiceError):
        guard.through(httpx2.Request("GET", "https://data.sec.gov/x"), lambda: sent.append(1))
    assert sent == []


def test_the_default_identity_does_not_ask_for_documents(monkeypatch):
    monkeypatch.setattr(guard, "documents_allowed", REAL_ALLOWED)
    monkeypatch.setenv("EDGAR_IDENTITY", env.DEFAULT_IDENTITY)
    for url in ("https://www.sec.gov/Archives/x", "https://efts.sec.gov/LATEST/x"):
        sent = []
        with pytest.raises(ServiceError) as error:
            guard.through(httpx2.Request("GET", url), lambda: sent.append(1))
        assert error.value.kind == "identity" and sent == []
    assert ask("https://data.sec.gov/submissions/CIK.json")
    monkeypatch.setenv("EDGAR_IDENTITY", "")
    assert not guard.documents_allowed()


def test_a_new_identity_lifts_an_identity_cool_down(monkeypatch):
    monkeypatch.setenv("EDGAR_IDENTITY", "first")
    body = b"Your Request Originates from an Undeclared Automated Tool"
    assert refused(status=403, body=body).kind == "identity"
    assert refused().kind == "identity"
    monkeypatch.setenv("EDGAR_IDENTITY", "second")
    assert ask()


def test_requests_keep_the_shared_pace(monkeypatch, folder):
    now = clock(monkeypatch)
    (folder / "rate-limit").write_text("1")
    monkeypatch.setattr(guard, "_pace", REAL_PACE)
    started = now[0]
    for _ in range(3):
        ask()
    assert now[0] - started == pytest.approx(2.0)
    # A time from the future must not stall requests.
    (folder / "sec-pace").write_text(repr(now[0] + 3600))
    before = now[0]
    ask()
    assert now[0] - before <= 1.0


def test_the_rate_is_capped(monkeypatch, folder):
    monkeypatch.setenv("EDGAR_RATE_LIMIT_PER_SEC", "50")
    assert guard.rate_limit() == env.MAX_RATE_LIMIT
    (folder / "rate-limit").write_text("1\n")
    assert guard.rate_limit() == 1
    (folder / "rate-limit").write_text("fast")
    monkeypatch.setenv("EDGAR_RATE_LIMIT_PER_SEC", "0")
    assert guard.rate_limit() == env.MAX_RATE_LIMIT
    assert env._rate_limit("9") == 5 and env._rate_limit("x") == 5 and env._rate_limit("2") == 2


def test_damaged_state_is_ignored(folder):
    (folder / "sec-cooldown.json").write_bytes(b"\xff not json")
    (folder / "sec-pace").write_text("abc")
    assert ask()


def test_the_transports_go_through_the_guard():
    guard.install()
    assert httpx2.HTTPTransport.handle_request.__qualname__.startswith("install.")
    assert httpx2.AsyncHTTPTransport.handle_async_request.__qualname__.startswith("install.")


def test_a_damaged_cache_entry_is_fetched_again(tmp_path):
    from httpxthrottlecache.filecache.transport import CachingTransport, FileCache

    guard.install()
    url = "https://data.sec.gov/submissions/x.json"
    rules = {"data.sec.gov": {".*": True}}
    asked = []

    def answer(request):
        asked.append(request)
        dated = {"Date": formatdate(usegmt=True), "Last-Modified": formatdate(0, usegmt=True)}
        return httpx2.Response(200, headers=dated, content=iter([b'{"n": %d}' % len(asked)]))

    path = FileCache(tmp_path).to_path("data.sec.gov", "/submissions/x.json", "")
    path.parent.mkdir(parents=True)
    record = path.with_suffix(path.suffix + ".meta")
    for damaged in ("", '{"fetched": 1'):
        asked.clear()
        path.write_bytes(b"{}")
        record.write_text(damaged)
        transport = CachingTransport(
            cache_dir=tmp_path, cache_rules=rules, transport=httpx2.MockTransport(answer)
        )
        # Asked of the transport itself: the tests cut clients off above it.
        for _ in range(2):  # healed by the first, the second is from the cache
            answered = transport.handle_request(httpx2.Request("GET", url))
            answered.read()
            answered.close()
            assert answered.json() == {"n": 1}
        assert len(asked) == 1
