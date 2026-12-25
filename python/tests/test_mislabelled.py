"""Oracle's annual reports give the year's revenue the fourth quarter's dates too."""

from datetime import date

from rustbar_edgar.methods._periods_table import Cell, mislabelled_quarters

YEAR = (date(2021, 6, 1), date(2022, 5, 31))
Q3 = (date(2021, 12, 1), date(2022, 2, 28))
Q4 = (date(2022, 3, 1), date(2022, 5, 31))


def series(**values) -> dict:
    spans = {"year": YEAR, "q3": Q3, "q4": Q4}
    return {spans[k]: Cell(v, *spans[k]) for k, v in values.items()}


def test_a_quarter_with_the_whole_years_figure_is_left_out() -> None:
    assert mislabelled_quarters(series(year=42440, q3=10513, q4=42440)) == [Q4]


def test_a_real_quarter_stays() -> None:
    assert mislabelled_quarters(series(year=42440, q3=10513, q4=11840)) == []
    # Everything can fall in one quarter: a sale of a division, a first quarter in business.
    assert mislabelled_quarters(series(year=500, q4=500)) == []
    assert mislabelled_quarters(series(year=500, q3=0, q4=500)) == []
