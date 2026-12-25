"""The second reading of a filing, and what it says of the first."""

from datetime import date, timedelta
from types import SimpleNamespace

import pytest

from rustbar_edgar.clean import headings, instance
from rustbar_edgar.methods import events, verify

from test_facts_kept import INSTANCE


def test_an_instance_is_read_without_its_parts():
    found = instance.figures(INSTANCE.encode())
    assert ("Revenue", "2025-01-01", "2025-12-31", 3809054300000.0) in found
    assert sum(f.name == "Revenue" for f in found) == 1  # the segment's 1 is left out
    assert not any(f.name == "CostOfSales" for f in found)  # nil
    with pytest.raises(ValueError):
        instance.figures(b'<!DOCTYPE x [<!ENTITY a "b">]><x/>')


def test_which_document_has_the_figures():
    assert instance.instance_name(["ko-20251231.xsd", "ko-20251231_htm.xml", "ko-20251231_cal.xml"]) == "ko-20251231_htm.xml"
    assert instance.instance_name(["o-20101231_cal.xml", "o-20101231.xml"]) == "o-20101231.xml"
    assert instance.instance_name(["R1.htm"]) is None


@pytest.mark.parametrize("shown, filed, alike", [
    (611765815, 611766000, True),   # rounded in a later report
    (-354, 354, True),              # an outflow
    (3.09, 3.09, True), (3.09, 3.08, False),
    (611765815, 611767000, False), (4214, 4215, False), (0, 0, True), (0, 5, False),
    (1_449_000, 1_000_000, False),  # one digit is no figure to round to
])
def test_what_counts_as_the_same(shown, filed, alike):
    assert instance.same(shown, filed) is alike


def test_each_figure_is_looked_up_in_its_filing(monkeypatch):
    from rustbar_edgar.context import Context
    from rustbar_edgar.methods._periods_table import Cell, Row

    y = (date(2025, 1, 1), date(2025, 12, 31))
    cell = lambda value, concept, *flags: Cell(value, *y, ("a",), flags, concept)  # noqa: E731
    row = Row("FY2025", *y, {
        "revenue": cell(100, "us-gaap:Revenues"), "net_income": cell(7, "us-gaap:NetIncomeLoss"),
        "income_tax": cell(3, "us-gaap:IncomeTaxExpenseBenefit"), "gross_profit": cell(40, None, "derived"),
        "operating_income": cell(9, None)})
    data = SimpleNamespace(entity={"name": "Test"}, filings={"a": ("10-K", y[1], y[1])}, source=lambda t, a: None)
    monkeypatch.setattr(verify, "load", lambda *_: data)
    monkeypatch.setattr(verify, "statement_rows", lambda *_: [row])
    monkeypatch.setattr(verify.companies, "resolve", lambda _: None)
    monkeypatch.setattr(verify, "_filing", lambda *_: None)
    monkeypatch.setattr(verify, "read_instance", lambda _: [
        ["Revenues", "2025-01-01", "2025-12-31", 100.0], ["NetIncomeLoss", "2025-01-01", "2025-12-31", 8.0],
        ["OperatingIncomeLoss", "2025-01-01", "2025-12-31", 9.0]])
    table = verify.verify(Context(), "x", "income", "annual")
    assert {r["values"][1]: r["values"][4] for r in table.rows} == {
        "revenue": "match", "net_income": "differs", "income_tax": "absent", "gross_profit": "calculated",
        "operating_income": "match"}


@pytest.mark.parametrize("heading, end, days", [
    ("Three Months Ended October 2, 2026 - Net income", date(2026, 10, 2), 91),
    ("13 Weeks Ended - October 31, 2026", date(2026, 10, 31), 91),
    ("Aug 2 - 2026", date(2026, 8, 2), None), ("Year Ended December 31, 2025", date(2025, 12, 31), 365)])
def test_the_period_a_heading_names(heading, end, days):
    assert headings.period_of(heading) == (end, days)


@pytest.mark.parametrize("heading", [None, "Change", "Q3 2026", "June 30, 2026 and June 30, 2025", "February 30, 2026"])
def test_a_heading_with_no_one_period(heading):
    assert headings.period_of(heading) is None


def test_a_release_figure_is_confirmed_by_the_report_that_followed(monkeypatch):
    end, filed = date(2026, 9, 30), date(2026, 11, 4)

    def item(value):
        fact = SimpleNamespace(value=value, filed=filed)
        return SimpleNamespace(fact=fact, first=fact)

    concepts = {"us-gaap:Revenues": {"USD": {(end - timedelta(days=91), end): item(4214000000),
                                             (end - timedelta(days=273), end): item(9000000)}}}
    monkeypatch.setattr(events, "load", lambda *_: SimpleNamespace(concepts=concepts))
    confirm = events._confirmations(None, "x")
    assert confirm("Three Months Ended September 30, 2026", 4214e6, "amount") == filed
    assert confirm("Nine Months Ended September 30, 2026", 4214e6, "amount") is None
    assert confirm("Nine Months Ended September 30, 2026", 9e6, "amount") is None  # one digit proves nothing
    assert confirm("Operating income", 4214e6, "amount") is None
