"""Financial methods on cut-down recordings of SEC's companyfacts (data.sec.gov)."""

from __future__ import annotations

from pathlib import Path

import pytest

from rustbar_edgar import guard
from rustbar_edgar.errors import ServiceError
from rustbar_edgar.methods import _lines, segments as segmenting

from conftest import Web, rows

FILERS = {"AAPL": 320193, "NVDA": 1045810, "GE": 40545, "TSM": 1046179}
XBRL_10Q = Path(__file__).parent / "recorded/tests/fixtures/attachments/aapl/20250329"


@pytest.fixture
def sec(web: Web, monkeypatch: pytest.MonkeyPatch) -> Web:
    """As a user who has given no contact: only data.sec.gov may be asked."""
    monkeypatch.setattr(guard, "documents_allowed", lambda: False)
    for ticker, cik in FILERS.items():
        web.answer(f"companyfacts/CIK{cik:010d}", f"financials/{ticker}.facts.json.gz")
        web.answer(f"submissions/CIK{cik:010d}", f"financials/{ticker}.sub.json.gz")
    return web


def by_period(table: dict) -> dict[str, dict]:
    return {row["period"]: row for row in rows(table)}


def flags(table: dict, period: str, column: str) -> list[str]:
    return next(r["flags"].get(column, []) for r in table["rows"] if r["key"] == period)


def statement(run, company: str = "AAPL", **params: object) -> dict:
    return run("financials", company=company, **params)


def test_annual_income(run, sec) -> None:
    table = statement(run)
    year = by_period(table)["FY2026"]
    assert year["revenue"] == 478_834_000_000
    assert year["net_income"] == 132_175_000_000
    assert year["eps_diluted"] == 8.98
    assert year["period_end"] == "2026-09-26"
    assert table["currency"] == "USD"
    assert table["sources"][0]["form"] == "10-K"
    assert all(c["ok"] for c in table["checks"])
    assert all(url.startswith("https://data.sec.gov/") for url in sec.requested)


@pytest.mark.parametrize("line", ["revenue", "net_income", "operating_income"])
def test_four_quarters_make_the_year_and_the_trailing_year(run, sec, line: str) -> None:
    year = by_period(statement(run))["FY2026"]
    quarters = by_period(statement(run, period="quarterly"))
    assert sum(quarters[f"FY2026Q{n}"][line] for n in (1, 2, 3, 4)) == year[line]
    assert by_period(statement(run, period="ttm"))["TTM FY2026Q4"][line] == year[line]


def test_fourth_quarter_is_derived_and_eps_recomputed(run, sec) -> None:
    table = statement(run, period="quarterly")
    fourth = by_period(table)["FY2026Q4"]
    assert "derived" in flags(table, "FY2026Q4", "revenue")
    assert {"derived", "recomputed"} <= set(flags(table, "FY2026Q4", "eps_diluted"))
    assert fourth["eps_diluted"] == pytest.approx(
        fourth["net_income"] / fourth["shares_diluted"], abs=1e-4)


def test_cash_flow_rolls_forward(run, sec) -> None:
    table = statement(run, statement="cash_flow")
    year = by_period(table)["FY2026"]
    assert year["operating_cash_flow"] == 145_097_000_000
    assert year["free_cash_flow"] == year["operating_cash_flow"] - year["capital_expenditures"]
    assert year["cash_end"] - year["cash_beginning"] == year["net_change_in_cash"]
    assert table["checks"] and all(c["ok"] for c in table["checks"])


@pytest.mark.parametrize("company", ["AAPL", "NVDA", "TSM"])
def test_balance_sheet_balances(run, sec, company: str) -> None:
    table = statement(run, company, statement="balance", limit=3)
    for row in rows(table):
        assert row["total_assets"] == row["total_liabilities"] + row["total_equity"] + (
            row.get("temporary_equity") or 0)
    assert table["checks"] and all(c["ok"] for c in table["checks"])


def test_splits_put_per_share_figures_on_one_basis(run, sec) -> None:
    table = statement(run, "NVDA")
    year = by_period(table)["FY2022"]
    assert year["eps_diluted"] == 0.385  # filed as 3.85 before the 10-for-1 split
    assert "split_adjusted" in flags(table, "FY2022", "eps_diluted")


def test_restatements_and_their_first_reported_values(run, sec) -> None:
    latest = statement(run, "GE", statement="balance")
    first = statement(run, "GE", statement="balance", view="as_first_reported")
    assert by_period(latest)["FY2021"]["total_assets"] == 205_378_000_000
    assert "restated" in flags(latest, "FY2021", "total_assets")
    assert by_period(first)["FY2021"]["total_assets"] == 198_874_000_000


def test_quarters_left_behind_by_a_restated_year_are_marked(run, sec) -> None:
    table = statement(run, "GE", period="quarterly", limit=30)
    for quarter in (1, 2, 3, 4):
        assert "suspect" in flags(table, f"FY2022Q{quarter}", "revenue")
    assert any("FY2022" in warning for warning in table["warnings"])


def test_as_reported_keeps_the_filers_names(run, sec) -> None:
    table = statement(run, view="as_reported")
    concept = "RevenueFromContractWithCustomerExcludingAssessedTax"
    assert by_period(table)["FY2026"][concept] == 478_834_000_000


def test_foreign_filer_reports_its_own_currency_and_no_quarters(run, sec) -> None:
    table = statement(run, "TSM")
    assert table["currency"] == "TWD"
    assert by_period(table)["FY2024"]["eps_diluted"] == 44.67
    with pytest.raises(ServiceError) as error:
        statement(run, "TSM", period="quarterly")
    assert error.value.kind == "no_data"


def test_ratios_and_key_stats(run, sec) -> None:
    year = by_period(run("ratios", company="AAPL"))["FY2026"]
    assert year["net_margin"] == pytest.approx(132_175 / 478_834, abs=1e-6)
    assert year["revenue_growth"] == pytest.approx(478_834 / 416_161 - 1, abs=1e-6)
    [figures] = rows(run("key_stats", company="AAPL"))
    assert figures["basis"] == "trailing twelve months"
    assert figures["revenue"] == 478_834_000_000


def test_series_is_dated_when_each_figure_became_public(run, sec) -> None:
    points = rows(run("fundamental_series", company="AAPL", metric="revenue"))
    assert [p["date"] for p in points] == sorted(p["date"] for p in points)
    assert all(p["date"] > p["period_end"] for p in points)
    assert points[-1]["date"] == "2026-11-03"


def test_facts_concept_and_frames(run, sec, web: Web) -> None:
    found = rows(run("concept", company="AAPL", concept="NetIncomeLoss", limit=5))
    assert found[0]["value"] is not None and found[0]["end"] == "2026-09-26"
    listed = run("facts", company="AAPL", search="Assets", limit=2)
    assert len(listed["rows"]) == 2 and listed["next"] == "2"
    web.answer("frames/us-gaap/Assets/USD/CY2025Q4I", (
        b'{"label":"Assets","data":[{"cik":1,"entityName":"SMALL CO","val":5,"end":"2025-12-31",'
        b'"accn":"0000000001-26-000001"},{"cik":2,"entityName":"BIG CO","val":9,'
        b'"end":"2025-12-31","accn":"0000000002-26-000001"}]}'))
    ranked = rows(run("frames", concept="Assets", period="cy2025q4i"))
    assert [r["value"] for r in ranked] == [9, 5]


def test_chart_events(run, sec) -> None:
    table = run("chart_events", company="AAPL", kinds=["report", "earnings"])
    found = rows(table)
    assert {r["kind"] for r in found} == {"report", "earnings"}
    assert [r["date"] for r in found] == sorted((r["date"] for r in found), reverse=True)


def test_segments_need_a_contact(run, web: Web, monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.setattr(guard, "documents_allowed", lambda: False)
    with pytest.raises(ServiceError) as error:
        run("segments", company="AAPL")
    assert error.value.kind == "identity"
    assert not web.requested


def test_segments_of_a_recorded_10q() -> None:
    from edgar.xbrl import XBRL

    xbrl = XBRL.from_directory(XBRL_10Q)
    table = segmenting.segment_table(xbrl, "quarterly", None, {"accession": "a", "url": None})
    result = table.to_dict()
    latest = [r for r in rows(result) if r["end"] == "2025-03-29"]
    revenue = {(r["breakdown"], r["member"]): r["revenue"] for r in latest}
    assert revenue[("Product or service", "iPhone")] == 46_841_000_000
    assert any(r["subtotal"] for r in latest if r["breakdown"] == "Product or service")
    assert result["checks"] and all(c["ok"] for c in result["checks"])


def test_part_of_a_filers_debt_is_not_called_its_total() -> None:
    """TSMC tags bank loans as LongtermBorrowings and its far larger bonds apart."""
    lines = {line.key: line.concepts for line in _lines.BALANCE}
    assert "ifrs-full:Borrowings" in lines["debt_reported_total"]
    assert "ifrs-full:LongtermBorrowings" not in lines["long_term_debt"]
    assert "ifrs-full:LongtermBorrowings" not in lines["debt_reported_total"]
