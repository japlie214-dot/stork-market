"""A release's figures under the words that stand over them on the page."""

from types import SimpleNamespace

from edgar.earnings import EarningsRelease

from rustbar_edgar.clean import headings
from rustbar_edgar.methods.events import _COUNT, release_tables


def _read(html):
    return headings.every_table(f"<html><body>{html}</body></html>")


def _row(*cells):
    return "<tr>" + "".join(
        f'<td colspan="{c[1]}">{c[0]}</td>' if isinstance(c, tuple) else f"<td>{c}</td>" for c in cells) + "</tr>"


#: As ExxonMobil prints it: the lines' names stand in the middle.
MIDDLE = "<table>" + _row("3Q26", "2Q26", "Dollars in millions", "YTD 2026", "YTD 2025") + _row(
    "7,088", "7,927", "Upstream", "20,752", "17,837") + _row(
    "735", "1,131", "Chemical Products", "1,976", "1,081") + "</table>"


def test_names_in_the_middle():
    (table,) = _read(MIDDLE)
    label, line = table[0]
    assert label == "Upstream"
    assert [(f.number, f.heading) for f in line] == [
        (7088, "3Q26"), (7927, "2Q26"), (20752, "YTD 2026"), (17837, "YTD 2025")]


def test_two_rows_of_headings_and_empty_columns():
    # As Deere's: nothing under Financial Services, then the eliminations.
    (table,) = _read("<table>" + _row("", ("EQUIPMENT", 2), ("SERVICES", 2), ("ELIMINATIONS", 2))
                     + _row("", "2026", "2025", "2026", "2025", "2026", "2025")
                     + _row("Cost of sales", "7,853", "7,950", "\u200b", "", "(11)", "(6)") + "</table>")
    assert [(f.number, f.heading) for f in table[0][1]] == [
        (7853, "EQUIPMENT - 2026"), (7950, "EQUIPMENT - 2025"),
        (-11, "ELIMINATIONS - 2026"), (-6, "ELIMINATIONS - 2025")]


def test_a_table_over_two_pages_keeps_its_headings():
    first = "<table>" + _row("", "2026", "2025") + _row("Cash used", "(5)", "(7)") + "</table>"
    second = "<table>" + _row("Cash at the end", "9,146", "6,943") + "</table>"
    assert [f.heading for f in _read(first + second)[1][0][1]] == ["2026", "2025"]
    # Another table with fewer figures is not its second half.
    other = "<table>" + _row("Employees", "9,146") + "</table>"
    assert _read(first + other)[1][0][1][0].heading is None


def test_units_of_each_figure():
    html = ("<html><body><p>Results (in millions, except per share data)</p><table>"
            + _row("(In millions, except per share data)", ("2026", 2), ("2025", 2), "% Change")
            + _row("Total revenues", "$22,226", "", "$20,944", "", "6")
            + _row("Net income", "4,300", "$1.09", "3,250", "$0.49", "32")
            + _row("Net investment losses", "(430)", "(0.67)", "(325)", "(0.49)", "(32)")
            + _row("Operating margin", "19.3%", "", "15.5%", "", "")
            + _row("Total expenses", "17,926", "", "17,694", "", "1") + "</table></body></html>")
    tables = release_tables(EarningsRelease(SimpleNamespace(content=html, document="x.htm")), html)
    rows = {label: [(h, n, k) for h, n, k in cells] for label, cells in tables[0]["rows"]}
    assert rows["Net investment losses"] == [
        ("2026", -430e6, "amount"), ("2026", -0.67, "per_share"),
        ("2025", -325e6, "amount"), ("2025", -0.49, "per_share"), ("% Change", -0.32, "percentage")]
    assert rows["Operating margin"][0] == ("2026", 0.193, "percentage")


def _heads(table):
    return [[(f.number, f.heading) for f in line] for _, line in table]


def test_hidden_cells_take_no_room():
    # Coca-Cola's: three cells not shown stand before the last figure.
    hidden = '<td colspan="3" style="display:none"></td>' * 3
    (table,) = _read("<table>" + _row("", "Tax rate", "Net income") +
                     f"<tr><td>Reported</td><td>16.1%</td>{hidden}<td>$4,009</td></tr></table>")
    assert _heads(table) == [[(16.1, "Tax rate"), (4009, "Net income")]]


def test_footnotes_numbers_are_no_figures():
    # Caterpillar's: a 2 of its own cell after the adjustment, and the notes beneath.
    body = ("<table>" + _row("", "2026", "Adjustments", "") + _row("Cost of goods sold", "11,673", "(2)", "2")
            + _row("Profit", "3,287", "5", "") + "</table>")
    notes = "<table>" + _row("1", "Elimination of revenues.") + _row("2", "Elimination of expenses.") + "</table>"
    (table,) = _read(body + "<p>Notes</p>" + notes)
    assert _heads(table) == [[(11673, "2026"), (-2, "Adjustments")], [(3287, "2026"), (5, "Adjustments")]]


def test_a_table_is_of_the_period_said_over_it():
    single = "<table>" + _row("Lease expirations", "274") + _row("Vacant dispositions", "(58)") + "</table>"
    (table,) = _read("<p>Activity for the three months ended September 30, 2026:</p>" + single)
    assert _heads(table)[0] == [(274, "for the three months ended September 30, 2026")]
    split = "<table>" + _row("", "Consolidated", "Financial") + _row("Sales", "9", "7") + "</table>"
    (table,) = _read("<p>For the Three Months Ended September 30, 2026</p>" + split)
    assert _heads(table)[0][0] == (9, "For the Three Months Ended September 30, 2026 - Consolidated")


def test_things_counted_are_not_money():
    def read(html):
        out = release_tables(EarningsRelease(SimpleNamespace(content=html, document="x.htm")), html)
        return {label: [(n, k) for _, n, k in cells] for label, cells in out[0]["rows"]}
    rows = read("<html><body><table>" + _row("(in millions)", "2026", "2025") + _row("Sales", "$354", "$312")
                + _row("Operating income", "100", "90") + _row("Employees", "81", "80")
                + _row("Equipment on operating leases", "7,400", "7,600")
                + _row("% Change", "7", "3") + "</table></body></html>")
    assert rows["Employees"] == [(81, "number"), (80, "number")]
    assert rows["Equipment on operating leases"][0] == (7.4e9, "amount")
    assert rows["% Change"] == [(0.07, "percentage"), (0.03, "percentage")]
    assert _COUNT.search("Full-time equivalent employees (at quarter end)")
    assert not _COUNT.search("Funds receivable and amounts held for customers")
