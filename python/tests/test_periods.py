from datetime import date

from rustbar_edgar.clean import periods as p
from rustbar_edgar.clean.calendar import FiscalCalendar

CALENDAR = FiscalCalendar("1231", [date(2024, 12, 31), date(2025, 12, 31)])


def amount(value, start, end, source="a", **more):
    return p.Amount(value, date.fromisoformat(end), date.fromisoformat(start), (source,), **more)


def ytd_year(year, q1, half, nine, full, source="a"):
    ends = (f"{year}-03-31", f"{year}-06-30", f"{year}-09-30", f"{year}-12-31")
    return [
        amount(value, f"{year}-01-01", end, f"{source}{i}")
        for i, (value, end) in enumerate(zip((q1, half, nine, full), ends))
        if value is not None
    ]


def values(quarters):
    return {key: quarters[key].value for key in sorted(quarters)}


def test_year_to_date_becomes_quarters():
    quarters = p.flow_quarters(ytd_year(2025, 10, 25, 45, 70), CALENDAR)
    assert values(quarters) == {(2025, 1): 10, (2025, 2): 15, (2025, 3): 20, (2025, 4): 25}
    assert quarters[(2025, 1)].flags == ()
    assert quarters[(2025, 4)].flags == ("derived",)
    assert quarters[(2025, 4)].sources == ("a3", "a2")
    assert quarters[(2025, 4)].start == date(2025, 10, 1)


def test_a_reported_quarter_beats_a_derived_one():
    items = ytd_year(2025, 10, 25, 45, 70) + [amount(16, "2025-04-01", "2025-06-30", "q2")]
    quarter = p.flow_quarters(items, CALENDAR)[(2025, 2)]
    assert (quarter.value, quarter.flags, quarter.sources) == (16, (), ("q2",))


def test_the_fourth_quarter_from_three_quarters_and_the_year():
    items = [
        amount(10, "2025-01-01", "2025-03-31"),
        amount(15, "2025-04-01", "2025-06-30"),
        amount(20, "2025-07-01", "2025-09-30"),
        amount(70, "2025-01-01", "2025-12-31"),
    ]
    quarters = p.flow_quarters(items, CALENDAR)
    assert quarters[(2025, 4)].value == 25
    assert quarters[(2025, 4)].flags == ("derived",)


def test_a_gap_is_not_filled():
    assert set(p.flow_quarters(ytd_year(2025, 10, None, None, 70), CALENDAR)) == {(2025, 1)}
    items = [amount(10, "2025-01-01", "2025-03-31"), amount(70, "2025-01-01", "2025-12-31")]
    assert set(p.flow_quarters(items, CALENDAR)) == {(2025, 1)}


def test_missing_values_and_nonsense_periods_are_ignored():
    items = [
        amount(None, "2025-01-01", "2025-03-31"),
        p.Amount(5, date(2025, 3, 31), None),
        amount(5, "2025-06-30", "2025-04-01"),
    ]
    assert p.flow_quarters(items, CALENDAR) == {}
    assert p.flow_quarters([], CALENDAR) == {}


def test_floats_do_not_grow_noise():
    quarters = p.flow_quarters(ytd_year(2025, 0.1, 0.3, None, None), CALENDAR)
    assert quarters[(2025, 2)].value == 0.2


def test_a_true_zero_quarter_stays_zero():
    quarters = p.flow_quarters(ytd_year(2025, 10, 10, None, None), CALENDAR)
    assert quarters[(2025, 2)].value == 0


def test_averages_are_recomputed_not_subtracted():
    shares = ytd_year(2025, 1000, 1010, 1020, 1030)
    quarters = p.average_quarters(shares, CALENDAR)
    # (1010 * 181 - 1000 * 90) / 91, not 1010 - 1000.
    assert quarters[(2025, 2)].value == 1020
    assert quarters[(2025, 2)].flags == ("derived", "recomputed")
    assert 1055 <= quarters[(2025, 4)].value <= 1065


def test_an_average_that_cannot_be_right_is_left_out():
    # A split between the two year-to-date figures.
    quarters = p.average_quarters(ytd_year(2025, 1000, 4000, None, None), CALENDAR)
    assert (2025, 2) not in quarters


def test_per_share_comes_from_its_parts():
    earnings = p.flow_quarters(ytd_year(2025, 100, 300, None, None), CALENDAR)
    shares = p.average_quarters(ytd_year(2025, 50, 50, None, None), CALENDAR)
    reported = [amount(2.0, "2025-01-01", "2025-03-31"), amount(9.9, "2025-01-01", "2025-06-30")]
    quarters = p.per_share(reported, CALENDAR, earnings, shares)
    assert quarters[(2025, 1)].value == 2.0 and quarters[(2025, 1)].flags == ()
    assert quarters[(2025, 2)].value == 4.0 and "recomputed" in quarters[(2025, 2)].flags
    assert p.per_share([], CALENDAR, earnings, {}) == {}


def two_years():
    items = ytd_year(2024, 1, 3, 6, 10) + ytd_year(2025, 10, 25, 45, 70)
    return p.flow_quarters(items, CALENDAR)


def test_trailing_twelve_months():
    quarters = two_years()
    assert p.ttm(quarters, (2025, 4)).value == 70
    assert p.ttm(quarters, (2025, 2)).value == 3 + 4 + 10 + 15
    assert p.ttm(quarters, (2025, 2)).start == date(2024, 7, 1)
    assert p.ttm(quarters, (2024, 3)) is None
    assert p.ttm(quarters, (2099, 1)) is None
    assert p.latest_quarter(quarters) == (2025, 4)
    assert p.latest_quarter({}) is None


def test_trailing_twelve_months_needs_four_consecutive_quarters():
    quarters = two_years()
    del quarters[(2025, 2)]
    assert p.ttm(quarters, (2025, 4)) is None
    assert p.ttm(quarters, (2025, 1)).value == 2 + 3 + 4 + 10


def test_trailing_per_share_is_not_a_sum_of_per_share():
    earnings = two_years()
    shares = p.average_quarters(ytd_year(2025, 10, 10, 10, 10), CALENDAR)
    assert p.ttm_average(shares, (2025, 4)).value == 10
    assert p.ttm_per_share(earnings, shares, (2025, 4)).value == 7.0
    assert p.ttm_per_share(earnings, {}, (2025, 4)) is None
