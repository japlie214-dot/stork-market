import httpx2
import pytest
from edgar import exceptions as ee

from rustbar_edgar import guard, registry
from rustbar_edgar.context import Context
from rustbar_edgar.dataset import Column, Dataset
from rustbar_edgar.errors import ServiceError, classify
from rustbar_edgar.registry import method
from conftest import fixture_bytes


def chained(outer, inner):
    outer.__cause__ = inner
    return outer


@pytest.mark.parametrize(
    "error, kind",
    [
        (ee.TooManyRequestsError("u", 30), "rate_limited"),
        (ee.IdentityNotSetError(), "identity"),
        (ee.TransportError("gone", status_code=404), "not_found"),
        (ee.TransportError("no", status_code=403), "identity"),
        (ee.TransportError("boom", status_code=503), "network"),
        (ee.TransportError("offline"), "network"),
        (httpx2.ConnectError("x"), "network"),
        (httpx2.ReadTimeout("x"), "network"),
        (ConnectionResetError(), "network"),
        (ee.CompanyNotFoundError("ZZZZ"), "not_found"),
        (ee.StatementNotFoundError("income"), "no_data"),
        (ee.ParsingError("bad xml"), "parse"),
        (ee.ValidationError("bad form"), "bad_request"),
        (chained(ee.ParsingError("x"), httpx2.ConnectError("y")), "network"),
        (KeyError("x"), "internal"),
        (ValueError("x"), "internal"),
    ],
)
def test_classify(error, kind):
    assert classify(error).kind == kind


def test_messages_are_short_and_retry_after_is_kept():
    out = classify(ee.TooManyRequestsError("u", 30)).to_dict()
    assert out["retry_after"] == 30 and len(out["message"]) < 200
    assert len(classify(RuntimeError("x" * 10_000)).message) <= 520


def test_secs_refusal_pages():
    assert guard.refusal(403, fixture_bytes("refused.html")) == "identity"
    assert guard.refusal(403, b"<title>Request Rate Threshold Exceeded</title>") == "rate_limited"
    assert guard.refusal(429, b"") == "rate_limited"
    assert guard.refusal(403, b"some other 403") == "network"
    assert guard.refusal(200, b"Undeclared Automated Tool") is None


def swallowing(monkeypatch, rows):
    """A method whose library hides a refused request, as parts of edgartools do."""
    monkeypatch.setattr(registry, "REGISTRY", dict(registry.REGISTRY))

    @method("swallow", title="Swallow", cache=60)
    def handler(ctx):
        try:
            httpx2.Client().get("https://www.sec.gov/anything")
        except ServiceError:
            pass
        table = Dataset("d", "D", [Column("a", "A")])
        for row in rows:
            table.add_row(row, [row])
        return table


def test_a_swallowed_refusal_is_not_read_as_no_data(web, monkeypatch):
    web.answer("sec.gov/anything", "refused.html", 403)
    swallowing(monkeypatch, [])
    with pytest.raises(ServiceError) as error:
        registry.call("swallow", {}, Context())
    assert error.value.kind == "identity"


def test_a_partial_answer_says_so_and_is_not_stored(web, monkeypatch, tmp_path):
    from rustbar_edgar.cache import ResultCache

    web.answer("sec.gov/anything", "refused.html", 403)
    swallowing(monkeypatch, ["x"])
    store = ResultCache(tmp_path / "r.sqlite")
    result = registry.call("swallow", {}, Context(store))
    assert result["warnings"][0].startswith("Possibly incomplete")
    # Built again, not served from the cache; the cool-down means SEC is not asked.
    again = registry.call("swallow", {}, Context(store))
    assert again["warnings"] and len(web.requested) == 1
