"""Tests are offline: SEC is answered from ``tests/fixtures`` or not at all.

``--live`` (or ``-m live``) also runs the tests marked ``live``.
"""

from __future__ import annotations

import gzip
import os
import tempfile
from pathlib import Path

import pytest

# Before rustbar_edgar is imported: it reads these into edgartools' settings.
if not os.environ.get("RUSTBAR_EDGAR_TEST_DIR"):
    os.environ["RUSTBAR_EDGAR_TEST_DIR"] = tempfile.mkdtemp(prefix="rustbar-edgar-test-")
os.environ["RUSTBAR_EDGAR_DIR"] = os.environ["RUSTBAR_EDGAR_TEST_DIR"]
os.environ.setdefault("EDGAR_RATE_LIMIT_PER_SEC", "1")

import httpx2  # noqa: E402

from rustbar_edgar import guard, registry  # noqa: E402
from rustbar_edgar.context import Context  # noqa: E402

FIXTURES = Path(__file__).parent / "fixtures"


def pytest_addoption(parser: pytest.Parser) -> None:
    parser.addoption("--live", action="store_true", help="run tests that talk to the SEC")


def pytest_collection_modifyitems(config: pytest.Config, items: list[pytest.Item]) -> None:
    if config.getoption("--live") or "live" in (config.getoption("-m") or ""):
        return
    skip = pytest.mark.skip(reason="talks to the SEC; use --live")
    for item in items:
        if "live" in item.keywords:
            item.add_marker(skip)


def fixture_bytes(name: str) -> bytes:
    data = (FIXTURES / name).read_bytes()
    return gzip.decompress(data) if name.endswith(".gz") else data


class Web:
    """A stand-in for SEC: ``web.answer(part_of_url, fixture)``."""

    def __init__(self) -> None:
        self.routes: list[tuple[str, int, bytes]] = []
        self.requested: list[str] = []

    def answer(self, part: str, fixture: str | bytes, status: int = 200) -> None:
        body = fixture if isinstance(fixture, bytes) else fixture_bytes(fixture)
        self.routes.insert(0, (part, status, body))

    def respond(self, request: httpx2.Request) -> httpx2.Response:
        url = str(request.url)
        self.requested.append(url)
        for part, status, body in self.routes:
            if part in url:
                return httpx2.Response(status, content=body, request=request)
        raise httpx2.ConnectError(f"offline test: nothing recorded for {url}", request=request)


@pytest.fixture(autouse=True)
def web(request: pytest.FixtureRequest, monkeypatch: pytest.MonkeyPatch) -> Web:
    """Every test but a live one is cut off from the network."""
    stand_in = Web()
    if "live" in request.keywords:
        return stand_in

    # The real politeness rules run over the stand-in network. No address is
    # invented: documents are simply declared allowed, and nothing waits.
    monkeypatch.setattr(guard, "documents_allowed", lambda: True)
    monkeypatch.setattr(guard, "_pace", lambda: None)

    # httpx2 passes ``request=`` by name from ``stream``: keep that parameter name.
    def send(client, request, *args, **kwargs):
        return guard.through(request, lambda: stand_in.respond(request))

    async def send_async(client, request, *args, **kwargs):
        return send(client, request)

    guard.reset()
    monkeypatch.setattr(httpx2.Client, "send", send)
    monkeypatch.setattr(httpx2.AsyncClient, "send", send_async)
    return stand_in


@pytest.fixture
def run():
    """Call a method as the server would, without a result cache."""
    registry.load_methods()

    def call(method: str, **params: object) -> dict:
        return registry.call(method, params, Context())

    return call


def rows(table: dict) -> list[dict]:
    """A dataset's rows as dictionaries."""
    keys = [column["key"] for column in table["columns"]]
    return [dict(zip(keys, row["values"], strict=True)) for row in table["rows"]]


@pytest.fixture(autouse=True)
def nothing_kept():
    """Every test reads its own companies, not those of the test before."""
    from rustbar_edgar.methods import _facts_data

    _facts_data._recent.clear()
