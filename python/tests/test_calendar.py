from datetime import date, timedelta

from rustbar_edgar.clean.calendar import FiscalCalendar, parse_fye, year_label

# Apple's real year ends: 52/53 weeks, last Saturday of September.
APPLE = [date(2022, 9, 24), date(2023, 9, 30), date(2024, 9, 28), date(2025, 9, 27)]


def quarter(calendar, start, end):
    period = calendar.label(date.fromisoformat(start), date.fromisoformat(end))
    return period.kind, period.key


def test_a_52_53_week_year():
    cal = FiscalCalendar("0926", APPLE)
    assert quarter(cal, "2022-09-25", "2022-12-31") == ("quarter", "FY2023Q1")  # 14 weeks
    assert quarter(cal, "2023-01-01", "2023-04-01") == ("quarter", "FY2023Q2")
    assert quarter(cal, "2022-09-25", "2023-04-01") == ("half", "FY2023H1")
    assert quarter(cal, "2022-09-25", "2023-07-01") == ("nine_months", "FY2023M9")
    assert quarter(cal, "2022-09-25", "2023-09-30") == ("annual", "FY2023")
    assert cal.label(None, date(2023, 9, 30)).key == "FY2023"
    assert cal.label(None, date(2023, 12, 30)).key == "FY2024Q1"


def test_years_not_yet_reported_are_extrapolated():
    cal = FiscalCalendar("0926", APPLE)
    assert quarter(cal, "2025-09-28", "2025-12-27") == ("quarter", "FY2026Q1")
    assert quarter(cal, "2025-09-28", "2026-09-26") == ("annual", "FY2026")
    assert quarter(cal, "2027-09-26", "2027-12-25") == ("quarter", "FY2028Q1")
    # And years before the first one seen.
    assert quarter(cal, "2019-09-29", "2020-09-26") == ("annual", "FY2020")


def test_a_year_ending_in_early_january_belongs_to_the_year_before():
    assert year_label(date(2023, 1, 1)) == 2022
    assert year_label(date(2026, 1, 31)) == 2026
    cal = FiscalCalendar("0101", [date(2022, 1, 2), date(2023, 1, 1), date(2023, 12, 31)])
    assert quarter(cal, "2022-01-03", "2023-01-01") == ("annual", "FY2022")
    assert quarter(cal, "2023-01-02", "2023-12-31") == ("annual", "FY2023")


def test_a_retailer_ending_in_january():
    cal = FiscalCalendar("0131", [date(2025, 1, 31), date(2026, 1, 31)])
    assert quarter(cal, "2025-02-01", "2025-04-30") == ("quarter", "FY2026Q1")
    assert quarter(cal, "2024-02-01", "2025-01-31") == ("annual", "FY2025")


def test_quarters_of_sixteen_and_twelve_weeks():
    cal = FiscalCalendar("0201", [date(2025, 2, 1), date(2026, 1, 31)])
    assert quarter(cal, "2025-02-02", "2025-05-24") == ("quarter", "FY2026Q1")
    assert quarter(cal, "2025-02-02", "2025-08-16") == ("half", "FY2026H1")
    assert quarter(cal, "2025-02-02", "2025-11-08") == ("nine_months", "FY2026M9")


def test_twelve_months_ending_mid_year_is_not_a_year():
    cal = FiscalCalendar("1231", [date(2024, 12, 31), date(2025, 12, 31)])
    assert quarter(cal, "2025-04-01", "2026-03-31")[0] == "other"


def test_a_changed_year_end_leaves_a_transition_period():
    # June year ends until 2024, December from then on, with a six-month stub.
    ends = [date(2023, 6, 30), date(2024, 6, 30), date(2025, 12, 31)]
    cal = FiscalCalendar("1231", ends, transition_ends=[date(2024, 12, 31)])
    assert quarter(cal, "2023-07-01", "2024-06-30") == ("annual", "FY2024")
    assert quarter(cal, "2024-07-01", "2024-12-31") == ("transition", "TP2024")
    assert quarter(cal, "2024-07-01", "2024-09-30")[1] == "TP2024Q1"
    assert quarter(cal, "2025-01-01", "2025-03-31") == ("quarter", "FY2025Q1")
    assert quarter(cal, "2025-01-01", "2025-12-31") == ("annual", "FY2025")


def test_a_declared_year_end_far_from_the_last_seen_starts_a_stub():
    cal = FiscalCalendar("1231", [date(2025, 6, 30)])
    assert cal.year_for(date(2025, 9, 30)).key == "TP2025"
    assert cal.year_for(date(2026, 3, 31)).key == "FY2026"


def test_missing_annual_reports_do_not_stretch_a_year():
    cal = FiscalCalendar("1231", [date(2018, 12, 31), date(2023, 12, 31)])
    year = cal.year_for(date(2021, 6, 30))
    assert (year.start, year.end) == (date(2021, 1, 1), date(2021, 12, 31))
    assert not year.transition


def test_without_any_information_the_calendar_year_is_used():
    cal = FiscalCalendar()
    assert quarter(cal, "2026-04-01", "2026-06-30") == ("quarter", "FY2026Q2")
    assert FiscalCalendar("garbage").label(None, date(2026, 12, 31)).key == "FY2026"


def test_year_end_text():
    assert parse_fye("0926") == (9, 26)
    assert parse_fye("--12-31") == (12, 31)
    assert parse_fye("0229") == (2, 29)
    for bad in (None, "", "1340", "0931", "92", "abcd"):
        assert parse_fye(bad) is None


def test_the_calendar_is_read_from_annual_reports_only():
    def year(end, form, count=3):
        return [(end - timedelta(days=363), end, form)] * count

    periods = (
        year(date(2024, 9, 28), "10-K", 40)
        + year(date(2025, 9, 27), "10-K/A", 30)
        + year(date(2025, 3, 29), "10-Q", 9)  # trailing twelve months
        + year(date(2025, 4, 30), "10-K", 1)  # a stray pension window
        + [(None, date(2025, 9, 27), "10-K")]
    )
    cal = FiscalCalendar.from_periods("0926", periods)
    assert cal.year_ends == [date(2024, 9, 28), date(2025, 9, 27)]


def test_a_transition_report_marks_its_stub():
    periods = [(date(2024, 7, 1), date(2024, 12, 31), "10-KT")] * 5
    cal = FiscalCalendar.from_periods("1231", periods)
    assert cal.year_for(date(2024, 12, 31)).transition
    assert FiscalCalendar.from_periods(None, []).year_ends == []
