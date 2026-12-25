"""One cause each, on small cuts of SEC's companyfacts: how debt is split, what
is left out, and the reports that are only half-yearly."""

from __future__ import annotations

from datetime import date

import pytest

from rustbar_edgar import guard
from rustbar_edgar.methods._facts_data import CompanyData, missing_report

from conftest import Web, rows

FILERS = {"TSM": 1046179, "SONY": 313838, "O": 726728, "BAC": 70858, "JPM": 19617,
          "ORCL": 1341439, "BRKB": 1067983, "PLTR": 1321655, "MET": 1099219}


@pytest.fixture
def cut(web: Web, monkeypatch: pytest.MonkeyPatch) -> Web:
    monkeypatch.setattr(guard, "documents_allowed", lambda: False)
    for name, cik in FILERS.items():
        web.answer(f"companyfacts/CIK{cik:010d}", f"financials/cut-{name}.facts.json.gz")
        web.answer(f"submissions/CIK{cik:010d}", f"financials/cut-{name}.sub.json.gz")
    return web


def sheet(run, name: str) -> tuple[dict, dict, dict]:
    """The newest balance sheet: its table, its figures and its cells."""
    table = run("financials", company=str(FILERS[name]), statement="balance")
    return table, rows(table)[0], table["rows"][0]["cells"]


@pytest.mark.parametrize(("name", "total"), [
    # Bonds 926,604.5 + bank loans 31,824.4 + the current part of both 59,857.9.
    ("TSM", 1_018_286_800_000),
    # "Borrowings" is the long-term debt alone; the short-term loans are added.
    ("SONY", 4_198_246_000_000),
    # Commercial paper is not all of the short-term borrowings.
    ("BAC", 386_304_000_000),
    # One figure with the current part, plus short-term borrowings; no deposits.
    ("JPM", 499_982_000_000),
    # Only the combined figure.
    ("ORCL", 129_541_000_000),
])
def test_total_debt_by_how_the_filer_splits_it(run, cut, name: str, total: int) -> None:
    table, row, cells = sheet(run, name)
    assert row["total_debt"] == total
    assert cells["total_debt"]["src"]
    assert all(table["sources"][i]["url"] for i in cells["total_debt"]["src"])


@pytest.mark.parametrize(("name", "why"), [
    ("O", "debt_incomplete"),
    ("BRKB", "debt_incomplete"),
    ("PLTR", "no_borrowings_listed"),
])
def test_blank_debt_says_why_and_is_not_zero(run, cut, name: str, why: str) -> None:
    table, _, _ = sheet(run, name)
    gone = {m["key"]: m for m in table["missing"]}
    assert gone["total_debt"]["why"] == why


def test_half_years_stand_in_where_no_quarter_is_tagged(run, cut) -> None:
    table = run("financials", company=str(FILERS["TSM"]), period="quarterly")
    assert [r["period"] for r in rows(table)] == ["FY2021H1", "FY2020H1"]
    assert any("half-years" in warning for warning in table["warnings"])


def test_exchange_effect_under_its_other_name(run, cut) -> None:
    table = run("financials", company=str(FILERS["MET"]), statement="cash_flow")
    year = next(r for r in rows(table) if r["period"] == "FY2022")
    assert year["fx_effect"] == -397_000_000


def test_a_prospectus_does_not_hide_a_missing_report() -> None:
    data = CompanyData({}, 1, None, {}, {}, {}, "USD", [], filings={  # type: ignore[arg-type]
        "q1": ("10-Q", date(2026, 4, 30), date(2026, 3, 31)),
        "p": ("424B5", date(2026, 10, 27), date(2026, 10, 27)),
    })
    assert "does not yet include" in missing_report(data, "10-Q", date(2026, 7, 29), "q2")
