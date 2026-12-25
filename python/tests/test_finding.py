"""The Finding methods over recorded SEC responses."""

import pytest

from rustbar_edgar import company as companies
from rustbar_edgar.errors import ServiceError
from conftest import fixture_bytes, rows

EIGHT_K = "0001140361-26-042798"
LISTINGS = (
    companies.Listing(320193, "Apple Inc.", ("AAPL",), ("Nasdaq",)),
    companies.Listing(1418121, "Apple Hospitality REIT, Inc.", ("APLE",), ("NYSE",)),
    companies.Listing(789019, "Microsoft Corp.", ("MSFT",), ("Nasdaq",)),
    companies.Listing(34088, "Exxon Mobil Corp.", ("XOM",), ("NYSE",)),
)


@pytest.fixture
def listings(monkeypatch):
    monkeypatch.setattr(companies, "listed_companies", lambda: LISTINGS)
    monkeypatch.setattr(companies, "search_all_filers", lambda query, limit=20: [])


@pytest.fixture
def sec(web, monkeypatch):
    from edgar._filings import get_filing_by_accession

    # edgartools keeps Filing objects, and their pages, for the life of the process.
    getattr(get_filing_by_accession, "cache_clear", lambda: None)()
    web.answer("/submissions/CIK0000320193.json", "submissions-aapl.json")
    web.answer("search-index", "efts-accession.json")
    web.answer("search-index?q=%22agentic", "efts-agentic.json")
    web.answer(f"{EIGHT_K}-index.html", "index-8k.html")
    web.answer(f"{EIGHT_K}.txt", "filing-8k.txt.gz")
    web.answer("action=getcurrent", "current-feed.xml")
    monkeypatch.setattr(companies, "_ticker_cik", lambda text: {"AAPL": 320193}.get(text.upper()))
    return web


def test_ranking():
    def best(query):
        return [m.listing.cik for m in companies.rank(query, LISTINGS)]

    assert best("apple")[:2] == [320193, 1418121]
    assert best("AAPL")[0] == 320193
    assert best("microsoft corporation") == [789019]
    assert best("exxon")[0] == 34088
    assert best("apple hosp")[0] == 1418121
    assert best("zzzzqqq") == [] and best("") == [] and best("!!!") == []


def test_resolving_what_a_user_types(listings, monkeypatch):
    monkeypatch.setattr(companies, "_ticker_cik", lambda text: None)
    assert companies.resolve_cik("0000320193") == 320193
    assert companies.resolve_cik("CIK789019") == 789019
    assert companies.resolve_cik("Microsoft") == 789019
    with pytest.raises(ServiceError) as error:
        companies.resolve_cik("Microsfot")
    assert error.value.kind == "not_found" and "Microsoft" in error.value.message
    for nothing in ("", "  ", "no such company at all"):
        with pytest.raises(ServiceError):
            companies.resolve_cik(nothing)


def test_search_companies(run, listings):
    table = run("search_companies", query="apple", limit=2)
    found = rows(table)
    assert [r["cik"] for r in found] == ["0000320193", "0001418121"]
    assert found[0] == {
        "cik": "0000320193", "name": "Apple Inc.", "ticker": "AAPL", "tickers": "AAPL",
        "exchange": "Nasdaq", "listed": True, "score": 99,
    }


def test_company_profile(run, sec):
    result = run("company", company="AAPL")["datasets"]
    profile = rows(result["profile"])[0]
    assert profile["cik"] == "0000320193"
    assert profile["name"] == "Apple Inc."
    assert profile["sic"] == "3571"
    assert profile["fiscal_year_end"] == "09-25"  # as SEC has it
    assert profile["website"] is None  # SEC sends ""
    assert "CUPERTINO" in profile["business_address"]
    assert result["profile"]["entity"]["tickers"] == ["AAPL"]
    assert {r["name"] for r in rows(result["former_names"])} >= {"Apple Computer Inc."}


def test_filings_are_filtered_and_paged(run, sec):
    table = run("filings", company="AAPL", form="10-K,8-K", limit=3)
    found = rows(table)
    assert len(found) == 3 and table["next"] == "3"
    assert {r["form"] for r in found} <= {"10-K", "8-K", "8-K/A", "10-K/A"}
    assert [r["filed"] for r in found] == sorted((r["filed"] for r in found), reverse=True)
    first = found[0]
    assert first["accession"] == EIGHT_K
    assert first["items"] == "8.01, 9.01"
    assert first["xbrl"] is True
    assert first["url"].endswith(f"{EIGHT_K}-index.html")
    assert first["document_url"].endswith("/000114036126042798/ef20085077_8k.htm")
    assert table["sources"][table["rows"][0]["src"][0]]["accession"] == EIGHT_K

    following = rows(run("filings", company="AAPL", form="10-K,8-K", limit=3, cursor="3"))
    assert not {r["accession"] for r in following} & {r["accession"] for r in found}


def test_filings_by_date_and_without_amendments(run, sec):
    table = run("filings", company="AAPL", start_date="2026-01-01", end_date="2026-11-03",
                amendments=False, limit=1000)
    found = rows(table)
    assert found and table["next"] is None
    assert all("2026-01-01" <= r["filed"] <= "2026-11-03" for r in found)
    assert not any(r["form"].endswith("/A") for r in found)
    empty = run("filings", company="AAPL", start_date="1801-01-01", end_date="1801-12-31")
    assert empty["rows"] == [] and empty["next"] is None


@pytest.mark.parametrize(
    "params",
    [
        {"start_date": "2026-02-01", "end_date": "2026-01-01"},
        {"start_date": "2000-01-01"},  # every filer for decades
        {"company": "AAPL", "cursor": "abc"},
    ],
)
def test_filings_refuses_nonsense(run, sec, params):
    with pytest.raises(ServiceError) as error:
        run("filings", **params)
    assert error.value.kind == "bad_request"


def test_filing(run, sec):
    result = run("filing", accession=EIGHT_K)["datasets"]
    detail = rows(result["filing"])[0]
    assert detail["form"] == "8-K"
    assert detail["company"] == "Apple Inc."
    assert detail["filed"] == "2026-11-09"
    assert detail["accepted"] == "2026-11-09T16:30:40"
    assert detail["period"] == "2026-11-05"
    assert detail["data_object"] == "EightK"
    assert detail["document_url"].endswith("ef20085077_8k.htm")
    assert rows(result["filers"]) == [{"cik": "0000320193", "name": "Apple Inc."}]


def test_attachments(run, sec):
    found = rows(run("attachments", accession=EIGHT_K.replace("-", "")))
    by_name = {r["document"]: r for r in found}
    exhibit = by_name["ef20085077_ex5-1.htm"]
    assert exhibit["exhibit"] and exhibit["sequence"] == 4 and exhibit["size"] == 19670
    assert exhibit["url"].startswith("https://www.sec.gov/Archives/")
    assert by_name["aapl-20261105.xsd"]["data"] is True
    assert by_name["0001140361-26-042798.txt"]["sequence"] is None


def test_an_empty_index_page_is_an_error_not_an_empty_list(run, sec):
    sec.answer(f"{EIGHT_K}-index.html", b"<html><body>nothing here</body></html>")
    with pytest.raises(ServiceError) as error:
        run("attachments", accession=EIGHT_K)
    assert error.value.kind == "parse"


def test_a_refused_page_is_an_identity_error(run, sec):
    sec.answer(f"{EIGHT_K}-index.html", fixture_bytes("refused.html"), 403)
    with pytest.raises(ServiceError) as error:
        run("filing", accession=EIGHT_K)
    assert error.value.kind == "identity"


def test_filing_document_sections(run, sec):
    document = run("filing_document", accession=EIGHT_K)["document"]
    assert document["title"] == "Apple Inc. 8-K"
    assert document["source"]["accession"] == EIGHT_K
    sections = {s["id"]: s for s in document["sections"]}
    assert "item_801" in sections and "Other Events" in sections["item_801"]["title"]
    assert "Floating Rate Notes" in sections["item_801"]["markdown"]
    assert "\n\n\n" not in sections["item_801"]["markdown"]

    one = run("filing_document", accession=EIGHT_K, section="item_801")["document"]
    assert [s["id"] for s in one["sections"]] == ["item_801"]
    whole = run("filing_document", accession=EIGHT_K, section="full")["document"]
    assert [s["id"] for s in whole["sections"]] == ["document"]
    with pytest.raises(ServiceError) as error:
        run("filing_document", accession=EIGHT_K, section="item_999")
    assert error.value.kind == "not_found"


def test_filing_document_of_an_exhibit(run, sec):
    by_name = run("filing_document", accession=EIGHT_K, document="EF20085077_EX5-1.HTM")
    by_number = run("filing_document", accession=EIGHT_K, document="4")
    assert by_name["document"]["sections"] == by_number["document"]["sections"]
    assert by_name["document"]["sections"][0]["markdown"]
    with pytest.raises(ServiceError) as error:
        run("filing_document", accession=EIGHT_K, document="nope.htm")
    assert error.value.kind == "not_found"


def test_current_filings_are_one_row_per_filing(run, sec):
    table = run("current_filings", form="4")
    found = rows(table)
    assert [r["form"] for r in found] == ["4", "4/A"]  # not 424B2
    assert found[0]["company"] == "Cook Timothy D"
    assert found[0]["filers"] == "Apple Inc."
    assert found[0]["accepted"].startswith("2026-12-23T18:30:05")
    assert table["next"] is None
    assert table["cleaning"] == [{"rule": "dedupe", "count": 1, "detail": "one row per filing"}]


def test_full_text_search(run, sec):
    table = run("full_text_search", query='"agentic AI"', form="10-K", limit=5)
    found = rows(table)
    assert len(found) == 4
    assert found[0]["documents"] == 2 and found[0]["company"] == "Global AI, Inc."
    assert found[0]["url"].endswith("/form10-k.htm")
    assert table["next"] == "5"
    url = sec.requested[-1]
    assert "forms=10-K" in url and "from=" not in url
    run("full_text_search", query='"agentic AI"', start_date="2025-01-01", cursor="100")
    assert "from=100" in sec.requested[-1] and "enddt=" in sec.requested[-1]


def test_full_text_search_needs_something_to_look_for(run, sec):
    for params in ({}, {"query": "x", "cursor": "20000"}):
        with pytest.raises(ServiceError) as error:
            run("full_text_search", **params)
        assert error.value.kind == "bad_request"


def test_offline_is_a_network_error(run, web, monkeypatch):
    from rustbar_edgar.errors import classify

    monkeypatch.setattr(companies, "_ticker_cik", lambda text: 789019)
    with pytest.raises(Exception) as error:
        run("company", company="MSFT")
    assert classify(error.value).kind == "network"


def test_forms(run):
    table = run("forms")
    found = {r["form"]: r for r in rows(table)}
    assert found["13F-HR"]["data_object"] == "ThirteenF"
    assert found["DEF 14A"]["parsed"] is True
    # Every form listed as parsed is one edgartools really parses.
    from rustbar_edgar.methods.forms import PARSED_FORMS

    assert [f for f in PARSED_FORMS if not found[f]["parsed"]] == []
    assert len(rows(run("forms", all=True))) > len(found) + 100
    assert [r["form"] for r in rows(run("forms", query="13f-h"))] == ["13F-HR"]


@pytest.mark.live
def test_live_filings():
    """data.sec.gov answers the default identity."""
    from rustbar_edgar import registry
    from rustbar_edgar.context import Context

    registry.load_methods()
    table = registry.call("filings", {"company": "320193", "form": "10-K", "limit": 2}, Context())
    assert [r["form"] for r in rows(table)] == ["10-K", "10-K"]


@pytest.mark.live
def test_live_full_text_search():
    from rustbar_edgar import registry
    from rustbar_edgar.context import Context

    registry.load_methods()
    table = registry.call("full_text_search", {"query": '"going concern"', "limit": 5}, Context())
    assert table["rows"] and table["next"]
