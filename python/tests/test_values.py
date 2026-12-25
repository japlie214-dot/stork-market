import math
from datetime import date, datetime, timedelta, timezone
from decimal import Decimal

import numpy as np
import pandas as pd
import pytest

from rustbar_edgar.clean import values as v


@pytest.mark.parametrize(
    "raw, expected",
    [
        ("1,234", 1234),
        ("$1,234,567", 1234567),
        ("(1,234)", -1234),
        ("$ (1,234)", -1234),
        ("($1,234)", -1234),
        ("-$5", -5),
        ("$-5", -5),
        ("−12.5", -12.5),  # a typographic minus
        ("US$ 3.50", 3.5),
        ("1,234 USD", 1234),
        ("1,234(2)(3)", None),  # not a shape filings use: unreadable
        ("1,234 (2)", 1234),
        ("1,234 (a)", 1234),
        ("(1,234)(2)", -1234),
        ("1,234*", 1234),
        ("1,234†", 1234),
        ("1,234¹", 1234),
        ("1,234 [3]", 1234),
        ("(5)", -5),
        ("0", 0),
        ("0.00", 0),
        ("(0)", 0),
        (".5", 0.5),
        ("5.", 5),
        ("1.5e6", 1500000),
        (" 1 234", None),
        ("478834000000.0", 478834000000),
        (12, 12),
        (12.0, 12),
        (12.5, 12.5),
        (Decimal("7.25"), 7.25),
        (np.float64("3"), 3),
        (np.int64(9), 9),
    ],
)
def test_parse_number(raw, expected):
    assert v.parse_number(raw) == expected
    assert type(v.parse_number(raw)) is type(expected)


@pytest.mark.parametrize(
    "raw",
    [
        None, "", "  ", "-", "—", "–", "N/A", "n/a", "None", "NaN", "nan", "nil", "*",
        float("nan"), float("inf"), -float("inf"), Decimal("NaN"), np.nan, pd.NA, pd.NaT,
        "inf", "Infinity", "0x1F", "1_000", "1,23", "12,34,567", "1.2.3", "abc", "about 5",
        "5 million", "25%", True, False, [], {}, b"5", "((5))", "-(5)", "--5", "1e999",
        "9" * 500, "(" * 100 + "1", object(),
    ],
)
def test_unreadable_numbers_are_missing(raw):
    assert v.parse_number(raw) is None


def test_a_zero_is_not_missing():
    assert v.parse_number("0") == 0
    assert not v.is_null(0)
    assert not v.is_null("0")
    assert not v.is_null(False)


@pytest.mark.parametrize(
    "raw, written, expected",
    [
        ("25.3%", "percent", 0.253),
        ("25.3%", "fraction", 0.253),
        ("25.3 percent", "fraction", 0.253),
        ("(4)%", "percent", -0.04),
        ("(4%)", "percent", -0.04),
        ("-0.5%", "percent", -0.005),
        (25.3, "percent", 0.253),
        (0.253, "fraction", 0.253),
        ("5.6% (1)", "percent", 0.056),
        ("", "percent", None),
        ("*", "percent", None),
        ("%", "percent", None),
        (float("nan"), "fraction", None),
    ],
)
def test_percent_is_a_fraction(raw, written, expected):
    assert v.parse_percent(raw, written=written) == expected


@pytest.mark.parametrize(
    "raw",
    [
        "2026-09-26", "2026-9-26", "2026-09-26T16:01:02", "2026-09-26 16:01:02",
        "2026-09-26-05:00", "2026-09-26Z", "20260926", "09/26/2026", "9-26-2026",
        "September 26, 2026", "Sep. 26, 2026", "Sept 26th 2026", "26-SEP-2026",
        "26 September 2026", date(2026, 9, 26), datetime(2026, 9, 26, 3),
        pd.Timestamp("2026-09-26"),
    ],
)
def test_dates(raw):
    assert v.parse_date(raw) == "2026-09-26"


@pytest.mark.parametrize(
    "raw",
    ["", "N/A", None, pd.NaT, "2026-02-30", "2026-13-01", "09/26/26", "26/09/2026",
     "Smarch 3, 2026", "0001-01-01", "9999-99-99", "yesterday", 20260926, "2026", "x" * 200],
)
def test_impossible_dates_are_missing(raw):
    assert v.parse_date(raw) is None


def test_datetimes_keep_their_zone():
    eastern = timezone(timedelta(hours=-5))
    assert v.parse_datetime("2026-10-30 16:01:02") == "2026-10-30T16:01:02"
    assert v.parse_datetime("20261030160102") == "2026-10-30T16:01:02"
    assert v.parse_datetime("2026-10-30T16:01:02Z") == "2026-10-30T16:01:02Z"
    assert v.parse_datetime(datetime(2026, 10, 30, 16, tzinfo=eastern)).endswith("-05:00")
    assert v.parse_datetime(datetime(2026, 10, 30, tzinfo=timezone.utc)).endswith("Z")
    assert v.parse_datetime("2026-10-30") is None
    assert v.parse_datetime("2026-10-30T99:00:00") is None


def test_booleans():
    assert [v.parse_bool(x) for x in (True, "true", "Yes", "1", 1, "X", "☒")] == [True] * 7
    assert [v.parse_bool(x) for x in (False, "false", "No", "0", 0, "☐")] == [False] * 6
    assert [v.parse_bool(x) for x in ("", "maybe", 2, None, 0.5)] == [None] * 5


def test_text():
    assert v.clean_text("  Apple\u00a0 \tInc.\u200b \n") == "Apple Inc."
    assert v.clean_text("a\x00b\x07c") == "abc"
    assert v.clean_text("lone \ud800 surrogate") == "lone surrogate"
    for nothing in ("", "  ", "-", "—", "N/A", "None", "nan", "<NA>", None, float("nan")):
        assert v.clean_text(nothing) is None
    # Real tickers that look like missing values.
    assert [v.clean_text(t) for t in ("NAN", "NA", "NONE")] == ["NAN", "NA", "NONE"]


@pytest.mark.parametrize(
    "raw, expected",
    [
        ("Net sales (1)", "Net sales"),
        ("Net sales(2)", "Net sales"),
        ("Revenue*", "Revenue"),
        ("Total assets¹:", "Total assets"),
        ("Cost of sales [1] (a)", "Cost of sales"),
        ("401(k)", "401(k)"),
        ("Section 16(a)", "Section 16(a)"),
        ("Year 2026", "Year 2026"),
        ("(1)", "(1)"),
    ],
)
def test_labels_lose_footnote_marks(raw, expected):
    assert v.clean_label(raw) == expected


def test_nothing_odd_reaches_the_wire():
    out = v.jsonable(
        {
            "a": float("nan"),
            "b": np.float32(1.5),
            "c": [pd.NA, pd.NaT, np.int8(3), date(2026, 1, 2)],
            "d": (Decimal("2.0"), Decimal("Infinity")),
            5: np.bool_(True),
        }
    )
    assert out == {
        "a": None, "b": 1.5, "c": [None, None, 3, "2026-01-02"], "d": [2, None], "5": True
    }
    assert not any(math.isnan(x) for x in [out["b"]])
    with pytest.raises(TypeError):
        v.jsonable(object())


def test_markdown_is_tidied():
    assert v.clean_markdown("a  \r\n\r\n\r\n\r\nb\x00\u200b\n") == "a\n\nb"
    assert v.clean_markdown(None) == ""
