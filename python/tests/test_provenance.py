"""Every figure names the filing that states it, and every blank says why.

The filings are checked against the recorded companyfacts itself, read here
without the service's code.
"""

from __future__ import annotations

import gzip
import json
from pathlib import Path

import pytest

from test_financials import FILERS, sec, statement  # noqa: F401

FIXTURES = Path(__file__).parent / "fixtures/financials"
PERIOD = {"period", "period_start", "period_end"}
WHY = {"never_tagged", "not_on_statement", "not_this_period", "only_yearly", "needs_parts", "bases_differ",
       "superseded", "base_not_positive"}


def told(table: dict, period: str, column: str) -> dict:
    return next(r["cells"][column] for r in table["rows"] if r["key"] == period)


def as_filed(ticker: str) -> dict[str, dict[tuple[str, str], set]]:
    """``accession -> (concept, end) -> values`` straight from SEC's file."""
    raw = json.loads(gzip.decompress((FIXTURES / f"{ticker}.facts.json.gz").read_bytes()))
    out: dict[str, dict] = {}
    for taxonomy, concepts in raw["facts"].items():
        for name, concept in concepts.items():
            for facts in concept["units"].values():
                for f in facts:
                    key = (f"{taxonomy}:{name}", f["end"])
                    out.setdefault(f["accn"], {}).setdefault(key, set()).add(f["val"])
    return out


@pytest.mark.parametrize("ticker", list(FILERS))
@pytest.mark.parametrize("name", ["income", "balance", "cash_flow"])
@pytest.mark.parametrize("period", ["annual", "quarterly"])
def test_the_linked_filing_states_the_figure(run, sec, ticker, name, period) -> None:  # noqa: F811
    if ticker == "TSM" and period == "quarterly" and name != "balance":
        pytest.skip("reports no quarters")
    filed = as_filed(ticker)
    table = statement(run, ticker, statement=name, period=period, limit=40)
    columns = {c["key"]: c for c in table["columns"]}
    seen = 0
    for row in table["rows"]:
        values = dict(zip(columns, row["values"]))
        for key in columns.keys() - PERIOD:
            cell, marks = row["cells"][key], row["flags"].get(key, [])
            if values[key] is None:
                assert cell["why"] in WHY
                continue
            sources = [table["sources"][i] for i in cell["src"]]
            assert sources and all(s["url"] for s in sources), (row["key"], key)
            if "derived" in marks or "split_adjusted" in marks:
                continue
            concept = cell.get("concept") or columns[key]["concept"]
            stated = {v for (c, _), vs in filed[sources[0]["accession"]].items()
                      if c == concept for v in vs}
            assert any(abs(v - values[key]) <= abs(v) * 0.005 for v in stated), (row["key"], key)
            seen += 1
    assert seen > 20


def test_a_restated_figure_keeps_its_first_filing(run, sec) -> None:  # noqa: F811
    filed = as_filed("GE")
    table = statement(run, "GE", limit=40)
    first = {r["key"]: r for r in statement(run, "GE", view="as_first_reported", limit=40)["rows"]}
    found = 0
    for row in table["rows"]:
        for key, cell in row["cells"].items():
            if "first" not in cell:
                continue
            assert "restated" in row["flags"][key]
            before = table["sources"][cell["first_src"]]
            now = table["sources"][cell["src"][0]]
            assert before["filed"] <= now["filed"]
            assert before["accession"] in filed
            assert cell["first"] in first[row["key"]]["values"]
            found += 1
    assert found


def test_a_computed_figure_names_every_filing_it_is_from(run, sec) -> None:  # noqa: F811
    table = statement(run, period="quarterly", limit=8)
    fourth = next(r for r in table["rows"] if r["key"].endswith("Q4"))
    forms = [table["sources"][i]["form"] for i in fourth["cells"]["revenue"]["src"]]
    assert "derived" in fourth["flags"]["revenue"]
    assert {"10-K", "10-Q"} <= set(forms)


def test_ratios_cite_both_years(run, sec) -> None:  # noqa: F811
    table = run("ratios", company="AAPL", period="annual")
    row = table["rows"][0]
    growth = [table["sources"][i]["filed"] for i in row["cells"]["revenue_growth"]["src"]]
    assert growth
    oldest = table["rows"][-1]
    assert all("why" in c or c["src"] for c in oldest["cells"].values())


def test_blanks_say_why(run, sec) -> None:  # noqa: F811
    table = statement(run, "TSM", statement="balance")
    gone = {m["key"]: m for m in table["missing"]}
    assert gone["total_debt"]["why"] == "no_borrowings_listed"  # the cut has none
    assert not {c["key"] for c in table["columns"]} & gone.keys()
    stats = run("key_stats", company="TSM")
    assert stats["rows"][0]["cells"]["total_debt"]["why"] == "no_borrowings_listed"


def test_filings_of_an_earlier_registrant_are_linked_under_its_number() -> None:
    from types import SimpleNamespace as Made

    from rustbar_edgar.methods import _facts_data

    def company(cik: int, accessions: list[str], predecessor=None):
        facts = Made(get_all_facts=lambda: [Made(accession=a) for a in accessions])
        return Made(cik=cik, predecessor=predecessor, get_facts=lambda: facts)

    first = company(11, ["a"])
    second = company(22, ["a", "b"], first)
    assert _facts_data._earlier_filers(company(33, ["a", "b", "c"], second)) == {"a": 11, "b": 22}


def test_a_report_there_by_name_only_is_told() -> None:
    """TSMC's 20-F of 2026: 2 facts in SEC's data, about 700 of each year before."""
    from datetime import date
    from types import SimpleNamespace

    from rustbar_edgar.methods._facts_data import missing_report

    def data(newest: int):
        return SimpleNamespace(
            filings={"a": ("20-F", date(2024, 4, 18), None), "b": ("20-F", date(2025, 4, 17), None),
                     "c": ("20-F", date(2026, 4, 16), None)},
            counts={"a": 697, "b": 705, "c": newest})

    latest = ("20-F", date(2026, 4, 16), "c")
    assert "almost nothing of the 20-F filed 2026-04-16" in missing_report(data(2), *latest)
    assert missing_report(data(640), *latest) is None
    assert "does not yet include" in missing_report(data(640), "20-F", date(2027, 4, 1), "d")
    assert missing_report(data(640), "10-Q", date(2025, 1, 1), "d") is None
