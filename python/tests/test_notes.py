"""The notes to the statements: every figure once, in its column."""

import re
from types import SimpleNamespace

from rustbar_edgar.clean.prose import markdown
from rustbar_edgar.methods.notes import _title, note_sections

TABLE = """<div>Our debt was:</div><table>
<tr><td colspan="3"></td><td colspan="6" style="text-align:center">2025</td><td></td><td colspan="6">2024</td></tr>
<tr><td colspan="3">Notes due 2098<span style="position:relative;top:-3pt;font-size:6pt">2</span></td>
 <td>$</td><td colspan="4">26,945</td><td></td><td></td><td>$</td><td colspan="4">(618</td><td>)</td></tr>
<tr><td colspan="3">Rate</td><td colspan="5">3.6</td><td>%</td><td></td><td colspan="5">&#8212;</td><td>%</td></tr>
<tr><td colspan="3"></td><td>NT$</td><td colspan="5">NT$</td><td></td><td colspan="6"></td></tr>
</table><p>After <b>it</b>.</p><div style="display:none">hidden</div>"""


def test_a_table_keeps_every_figure_in_its_column():
    text = markdown(TABLE)
    assert text.split("\n") == [
        "Our debt was:", "",
        "|  | 2025 | 2024 |", "| --- | --- | --- |",
        # the footnote's mark is not a digit of the year it stands on
        "| Notes due 2098² | $26,945 | $(618) |",
        "| Rate | 3.6% | —% |",
        "|  | NT$ NT$ |  |",
        "", "After it."]


def test_bullets_and_bold_lines():
    text = markdown('<div><span style="font-weight:700">Debt</span></div><ul><li>one</li><li>two</li></ul>'
                    '<table><tr><td>•</td><td>three 3</td></tr></table>')
    assert text == "### Debt\n\n- one\n- two\n\n- three 3"


def test_titles():
    assert _title("Shareholders??? Equity") == "Shareholders’ Equity"
    assert _title("Company???s Debt ??? Notes") == "Company’s Debt – Notes"
    assert _title("NOTE 5 - INCOME TAXES") == "Income taxes"
    assert _title("U.S. DOLLAR AMOUNTS") == "U.S. dollar amounts"
    assert _title("APPLICATION OF NEW AND REVISED IFRSs") == "Application of new and revised IFRSs"


def test_lines_placed_one_by_one_are_paragraphs():
    lines = ["The Company is a dedicated foundry in the semiconductor industry which designs, writes",
             "and sells integrated circuits, and the reversal of the write-",
             "down of inventories.", "A second paragraph.", "INVENTORIES"]
    placed = "".join(f'<div style="position:var(--position)">{x}</div>' for x in lines * 3)
    assert markdown(placed).split("\n\n")[:3] == [
        "The Company is a dedicated foundry in the semiconductor industry which designs, writes "
        "and sells integrated circuits, and the reversal of the write-down of inventories.",
        "A second paragraph.", "INVENTORIES"]


def test_nothing_is_lost_from_nested_and_merged_cells():
    html = ('<table><tr><td rowspan="2">A</td><td>1</td><td>2</td></tr><tr><td>3</td><td>4</td></tr>'
            '<tr><td>B<table><tr><td>5</td><td>6</td></tr></table></td><td>7</td><td>8</td></tr></table>')
    assert sorted(re.findall(r"\d", markdown(html))) == list("12345678")
    assert "|  | 3 | 4 |" in markdown(html)


def test_sections_name_the_lines_they_are_about_and_the_marks():
    note = lambda title, html, *about: SimpleNamespace(title=title, html=html, expands=list(about))  # noqa: E731
    fact = SimpleNamespace(footnotes=["fn"], context_ref="c", element_id="us-gaap:Revenues",
                           numeric_value=3421000000.0, value="3421000000")
    context = SimpleNamespace(dimensions={"srt:ProductOrServiceAxis": "x:EliquisMember"},
                              period={"endDate": "2026-03-31"})
    xbrl = SimpleNamespace(_facts={"f": fact}, contexts={"c": context}, element_catalog={},
                           footnotes={"fn": SimpleNamespace(text="Excludes amortization")})
    sections = note_sections([
        note("5. DEBT AND BORROWINGS", "<p>We owe 5.</p>", "Commercial paper", "Commercial paper"),
        note("Insider Trading Arrangements", "<p>None.</p>"), note("Empty", None)], xbrl)
    assert [(s[0], s[1]) for s in sections] == [
        ("note-1", "Debt and borrowings"), ("marks", "Footnotes on single figures")]
    assert sections[0][2] == "→ Commercial paper\n\nWe owe 5."
    assert "| Revenues (Eliquis) | 2026-03-31 | 3,421,000,000 |" in sections[1][2]


def test_an_older_report_is_read_when_asked_for(monkeypatch):
    from types import SimpleNamespace

    import pytest

    from rustbar_edgar.context import Context
    from rustbar_edgar.errors import ServiceError
    from rustbar_edgar.methods import notes

    monkeypatch.setattr(notes.guard, "documents_allowed", lambda: True)
    monkeypatch.setattr(notes.companies, "resolve", lambda _: SimpleNamespace(cik=1))
    monkeypatch.setattr(notes.companies, "entity_of", lambda _: {"name": "Test"})
    old = SimpleNamespace(cik=1, form="10-K", accession_no="0000000001-15-000001", filing_date="2015-02-01")
    monkeypatch.setattr(notes.provenance, "get_filing", lambda _: old)
    monkeypatch.setattr(Context, "cached", lambda *_: [["note-1", "Leases", "Text"]])
    got = notes.notes(Context(), "x", "annual", "0000000001-15-000001")
    assert got["document"]["source"]["filed"] == "2015-02-01"
    with pytest.raises(ServiceError):  # a 10-K is no quarterly report
        notes.notes(Context(), "x", "quarterly", "0000000001-15-000001")
    old.cik = 2
    with pytest.raises(ServiceError):  # nor another company's
        notes.notes(Context(), "x", "annual", "0000000001-15-000001")
