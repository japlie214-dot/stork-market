"""Faults found by holding the service's answers against SEC's companyfacts."""

from __future__ import annotations

import threading
import time
from datetime import date
from email.utils import formatdate
from types import SimpleNamespace

import httpx2
import pytest

from rustbar_edgar import guard
from rustbar_edgar.clean import facts as factual, periods as period_math, scale
from rustbar_edgar.methods import _facts_data
from rustbar_edgar.methods.financials import statement_rows

from conftest import rows
from test_financials import by_period, flags, sec, statement  # noqa: F401  (sec: fixture)

NI = "us-gaap:NetIncomeLoss"
NCI = "us-gaap:ProfitLoss"


def fact(concept: str, value: float, start: str, end: str, filed: str = "2025-03-01",
         form: str = "10-Q", unit: str = "USD") -> factual.Fact:
    return factual.Fact(
        concept, value, date.fromisoformat(end), date.fromisoformat(start), unit=unit,
        accession=f"{form}-{end}", form=form, filed=date.fromisoformat(filed),
    )


def company(monkeypatch: pytest.MonkeyPatch, facts: list[factual.Fact]):
    monkeypatch.setattr(factual, "from_entity_fact", lambda item: item)
    monkeypatch.setattr(_facts_data.companies, "entity_of", lambda found: {"name": "Test"})
    found = SimpleNamespace(cik=1, data=SimpleNamespace(fiscal_year_end="1231"))
    return _facts_data.build(found, SimpleNamespace(get_all_facts=lambda: facts))


def year_of(concept: str, quarters: tuple[int, int, int, int], **how: str) -> list[factual.Fact]:
    """Year-to-date amounts as 10-Qs and a 10-K file them."""
    ends = ("2024-03-31", "2024-06-30", "2024-09-30", "2024-12-31")
    return [
        fact(concept, sum(quarters[: n + 1]), "2024-01-01", end,
             form="10-K" if n == 3 else "10-Q", **how)
        for n, end in enumerate(ends)
    ]


def test_a_quarter_is_never_one_definition_less_another(monkeypatch) -> None:
    """Net income with the noncontrolling share must not be cut from net income without."""
    filed = year_of(NI, (100, 100, 100, 100))
    with_nci = year_of(NCI, (130, 130, 130, 130))
    # Year to date without the share, three-month facts only with it (BRK-B's Q4).
    direct = fact(NI, 100, "2024-10-01", "2024-12-31", form="10-K")
    cash = year_of("us-gaap:NetCashProvidedByUsedInOperatingActivities", (1, 1, 1, 1))
    data = company(monkeypatch, filed + with_nci + cash + [direct])
    quarters = {r.key: r.cells["net_income"].value
                for r in statement_rows(data, "cash_flow", "quarterly") if "net_income" in r.cells}
    ttm = {r.key: r.cells["net_income"].value
           for r in statement_rows(data, "cash_flow", "ttm") if "net_income" in r.cells}
    assert set(quarters.values()) == {130}
    assert ttm["FY2024Q4"] == 520


def test_concepts_that_agree_fill_each_others_quarters(monkeypatch) -> None:
    annual = fact("us-gaap:PaymentsOfDividends", 40, "2024-01-01", "2024-12-31", form="10-K")
    common = year_of("us-gaap:PaymentsOfDividendsCommonStock", (10, 10, 10, 10))[:3]
    half = fact("us-gaap:PaymentsOfDividends", 20, "2024-01-01", "2024-06-30")
    cash = year_of("us-gaap:NetCashProvidedByUsedInOperatingActivities", (1, 1, 1, 1))
    data = company(monkeypatch, [annual, half, *common, *cash])
    paid = {r.key: r.cells["dividends_paid"].value
            for r in statement_rows(data, "cash_flow", "quarterly") if "dividends_paid" in r.cells}
    assert paid["FY2024Q4"] == 10


def test_a_rounded_note_does_not_replace_the_cash_flow_quarter(run, sec) -> None:  # noqa: F811
    table = statement(run, "NVDA", statement="cash_flow", period="quarterly")
    # NVDA tags "$6.0 billion" as the quarter; year to date gives 6,290 - 243.
    assert by_period(table)["FY2027Q2"]["dividends_paid"] == 6_047_000_000
    assert "derived" in flags(table, "FY2027Q2", "dividends_paid")


def test_a_round_figure_that_is_merely_reported_wins() -> None:
    assert not period_math._rounded_from(244_000_000, 243_000_000, 487_000_000, 244_000_000)
    assert not period_math._rounded_from(5_000_000_000, 5_000_000_000, 9_000_000_000, 4_000_000_000)
    assert period_math._rounded_from(6_000_000_000, 6_047_000_000, 6_290_000_000, 243_000_000)


def test_trailing_figures_carry_their_quarters_doubt(run, sec) -> None:  # noqa: F811
    quarters = statement(run, "GE", period="quarterly", limit=40)
    doubtful = next(r["key"] for r in quarters["rows"]
                    if "suspect" in r["flags"].get("net_income", []))
    trailing = statement(run, "GE", period="ttm", limit=40)
    assert "suspect" in flags(trailing, f"TTM {doubtful}", "net_income")
    assert any("suspect" in w for w in trailing["warnings"])


def test_shares_filed_in_thousands_are_flagged_and_never_divide_earnings(monkeypatch) -> None:
    shares = "us-gaap:WeightedAverageNumberOfDilutedSharesOutstanding"
    facts = year_of(NI, (100_000_000,) * 4)
    for year in (2019, 2020, 2021, 2022, 2023):
        facts.append(fact(shares, 500_000_000, f"{year}-01-01", f"{year}-12-31",
                          unit="shares", form="10-K"))
    # 2024 was tagged in thousands throughout.
    for end in ("2024-03-31", "2024-06-30", "2024-09-30", "2024-12-31"):
        facts.append(fact(shares, 500_000, "2024-01-01", end, unit="shares",
                          form="10-K" if end.endswith("12-31") else "10-Q"))
    data = company(monkeypatch, facts)
    rows_ = statement_rows(data, "income", "quarterly")
    first = next(r for r in rows_ if r.key == "FY2024Q1")
    assert first.cells["shares_diluted"].value == 500_000
    assert "suspect" in first.cells["shares_diluted"].flags
    assert all("eps_diluted" not in r.cells for r in rows_)


def test_scale_is_judged_against_the_whole_history() -> None:
    assert scale.far_from_usual([5e8, 5e8, 5e5, 5e5, 5e5, 5e8, 5e8]) == [2, 3, 4]
    assert scale.far_from_usual([1e8, 2e8, 9e8, 4e9]) == []


def test_a_source_names_the_period_the_filing_reports(monkeypatch) -> None:
    quarter = fact(NI, 100, "2024-01-01", "2024-03-31")
    # A dividend declared and a subsequent event, both after the quarter.
    later = factual.Fact("us-gaap:DividendsPayableAmountPerShare", 1, date(2024, 5, 2),
                         unit="USD", accession=quarter.accession, form="10-Q", filed=quarter.filed)
    cover = factual.Fact("dei:EntityCommonStockSharesOutstanding", 9, date(2024, 5, 9),
                         unit="shares", accession=quarter.accession, form="10-Q",
                         filed=quarter.filed)
    data = company(monkeypatch, [quarter, later, cover])
    assert data.filings[quarter.accession][2] == date(2024, 3, 31)


def test_frames_takes_the_unit_of_the_concept(run, web) -> None:
    web.answer("frames/us-gaap/EarningsPerShareDiluted/USD-per-shares/CY2025", (
        b'{"label": "EPS", "data": [{"cik": 1, "entityName": "A", "val": 2.5, '
        b'"accn": "0000000001-25-000001", "end": "2025-12-31"}]}'))
    table = run("frames", concept="EarningsPerShareDiluted", period="CY2025")
    assert rows(table)[0]["value"] == 2.5


def test_one_address_asked_at_once_is_fetched_once(tmp_path) -> None:
    """Concurrent requests used to fail on each other's half-written cache entry."""
    from httpxthrottlecache.filecache.transport import CachingTransport

    guard.install()
    asked: list[str] = []

    def answer(request: httpx2.Request) -> httpx2.Response:
        asked.append(str(request.url))
        time.sleep(0.05)
        return httpx2.Response(200, stream=httpx2.ByteStream(b'{"ok": 1}'), request=request,
                               headers={"Content-Type": "application/json",
                                                       "Date": formatdate(usegmt=True)})

    cache = CachingTransport(tmp_path, {r".*": {".*": True}},
                             transport=httpx2.MockTransport(answer))
    bodies, failures = [], []

    def fetch() -> None:
        try:
            request = httpx2.Request("GET", "https://data.sec.gov/same.json")
            bodies.append(cache.handle_request(request).read())
        except Exception as exc:  # noqa: BLE001
            failures.append(exc)

    threads = [threading.Thread(target=fetch) for _ in range(8)]
    for thread in threads:
        thread.start()
    for thread in threads:
        thread.join()
    assert not failures
    assert bodies == [b'{"ok": 1}'] * 8
    assert len(asked) == 1
