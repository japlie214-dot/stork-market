import pytest

from rustbar_edgar import cache, registry
from rustbar_edgar.context import Context
from rustbar_edgar.dataset import Column, Dataset
from rustbar_edgar.errors import ServiceError
from rustbar_edgar.registry import Param, method

calls: list[dict] = []


@pytest.fixture(autouse=True)
def echo(monkeypatch):
    monkeypatch.setattr(registry, "REGISTRY", dict(registry.REGISTRY))
    calls.clear()

    @method(
        "echo",
        title="Echo",
        params=[
            Param("company", "company", required=True),
            Param("limit", "int", default=10, minimum=1, maximum=50),
            Param("flag", "bool", default=False),
            Param("day", "date"),
            Param("form", "list"),
            Param("kind", choices=("annual", "quarterly"), default="annual"),
            Param("accession", "accession"),
        ],
        forms=["10-K"],
        cache=cache.LIST,
    )
    def handler(ctx, **params):
        calls.append(params)
        table = Dataset("echo", "Echo", [Column("n", "N", "float")])
        table.add_row("a", [float("nan")])
        return table


def test_parameters_are_converted():
    registry.call(
        "echo",
        {
            "company": 320193, "limit": "500", "flag": "true", "day": "10/30/2026",
            "form": "10-K, 10-Q,", "kind": "QUARTERLY", "accession": "000032019326000123",
        },
        Context(),
    )
    assert calls[0] == {
        "company": "320193", "limit": 50, "flag": True, "day": "2026-10-30",
        "form": ["10-K", "10-Q"], "kind": "quarterly", "accession": "0000320193-26-000123",
    }


def test_defaults():
    result = registry.call("echo", {"company": "AAPL", "limit": "", "day": None}, Context())
    assert calls[0]["limit"] == 10 and calls[0]["day"] is None and calls[0]["form"] is None
    assert result["rows"][0]["values"] == [None]


@pytest.mark.parametrize(
    "params",
    [
        {},
        {"company": "  "},
        {"company": "A", "nope": 1},
        {"company": {"x": 1}},
        {"company": True},
        {"company": "x" * 600},
        {"company": "A", "limit": "ten"},
        {"company": "A", "limit": 0},
        {"company": "A", "limit": 2.5},
        {"company": "A", "flag": "perhaps"},
        {"company": "A", "day": "2026-02-30"},
        {"company": "A", "form": {"10-K": 1}},
        {"company": "A", "form": ["x"] * 500},
        {"company": "A", "kind": "weekly"},
        {"company": "A", "accession": "../../etc/passwd"},
        ["company"],
    ],
)
def test_bad_requests(params):
    with pytest.raises(ServiceError) as error:
        registry.call("echo", params, Context())
    assert error.value.kind == "bad_request"
    assert calls == []


def test_unknown_method():
    with pytest.raises(ServiceError, match="unknown method"):
        registry.call("nope", {}, Context())


def test_answers_are_cached_until_refreshed(tmp_path):
    store = cache.ResultCache(tmp_path / "r.sqlite")
    first = registry.call("echo", {"company": "A"}, Context(store))
    assert registry.call("echo", {"company": "A", "limit": "10"}, Context(store)) == first
    assert len(calls) == 1
    registry.call("echo", {"company": "A", "refresh": "true"}, Context(store))
    assert len(calls) == 2


def test_every_method_module_loads_and_hello_lists_them():
    assert registry.load_methods() == {}
    hello = registry.call("hello", {}, Context())
    assert hello["protocol"] == 1 and hello["edgartools"] == "6.7.0"
    listed = {m["name"] for m in hello["methods"]}
    assert {
        "search_companies", "company", "filings", "filing", "filing_document",
        "attachments", "current_filings", "full_text_search", "forms", "echo",
    } <= listed
    assert "hello" not in listed
    echo = next(m for m in hello["methods"] if m["name"] == "echo")
    assert echo["forms"] == ["10-K"] and echo["params"][0]["required"]


def test_reserved_and_duplicate_names():
    with pytest.raises(ValueError):
        Param("refresh", "bool")
    with pytest.raises(ValueError):
        Param("x", "colour")
    with pytest.raises(ValueError, match="twice"):
        method("echo", title="again")(lambda ctx: None)
