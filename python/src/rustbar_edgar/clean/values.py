"""Cell values: numbers, percents, dates, flags and text as real types.

Every parser answers ``None`` for anything it cannot read for certain. A
missing value is never ``0`` and a true zero is never ``None``.
"""

from __future__ import annotations

import math
import re
import unicodedata
from collections.abc import Mapping
from datetime import date, datetime, timezone
from decimal import Decimal
from typing import Any, Literal

#: Spellings of "no value". Compared after stripping, case-sensitively for the
#: short ones so that tickers such as NAN or NONE survive as text.
_NULL_TEXT = frozenset({
    "", "-", "--", "---", "—", "–", "N/A", "n/a", "NA.", "N.A.", "n.a.",
    "None", "none", "null", "NULL", "NaN", "nan", "NaT", "<NA>", "None.",
})
_NULL_NUMBER = frozenset(t.casefold() for t in _NULL_TEXT) | {"na", "nil", "*", "**", "not applicable"}

_INVISIBLE = dict.fromkeys(map(ord, "​‌‍⁠﻿­"))
_SUPERSCRIPTS = "⁰¹²³⁴⁵⁶⁷⁸⁹"
_DAGGERS = "*†‡§¶"
_CURRENCY = re.compile(r"^(?:US\$|U\.S\.\$|USD|\$|€|£|¥)\s*|\s*(?:USD)$", re.IGNORECASE)
_PLAIN_NUMBER = re.compile(r"(?:\d+|\d{1,3}(?:,\d{3})+)(?:\.\d*)?(?:[eE][+-]?\d{1,3})?|\.\d+")
#: A footnote mark after a value that already has a digit: "1,234 (2)", "7.5%[a]".
_TRAILING_MARK = re.compile(
    rf"(?<=[\d)%])\s*(?:\[[0-9a-z]{{1,3}}\]|[{_DAGGERS}{_SUPERSCRIPTS}]+)$"
    r"|(?<=[\d)%])\s+\((?:\d{1,2}|[a-h])\)$"
    r"|(?<=\))\((?:\d{1,2}|[a-h])\)$"
)
_MAX_NUMBER_TEXT = 64


def _scalar(value: Any) -> Any:
    """Unwrap numpy and Arrow scalars; map pandas' missing markers to None."""
    if value is None or isinstance(value, (str, bool, int, float, Decimal, date)):
        # NaT is a datetime subclass that is not equal to itself.
        if isinstance(value, date) and value != value:
            return None
        return value
    if type(value).__name__ in ("NAType", "NaTType"):
        return None
    as_py = getattr(value, "as_py", None)
    if callable(as_py):
        return _scalar(as_py())
    item = getattr(value, "item", None)
    if callable(item):
        try:
            return _scalar(item())
        except (ValueError, TypeError):
            return value
    return value


def is_null(value: Any) -> bool:
    """True for every spelling of a missing value."""
    value = _scalar(value)
    if value is None:
        return True
    if isinstance(value, float):
        return not math.isfinite(value)
    if isinstance(value, Decimal):
        return not value.is_finite()
    if isinstance(value, str):
        return normalise_text(value) in _NULL_TEXT
    return False


def normalise_text(value: str) -> str:
    """Drop invisible and control characters, collapse runs of white space."""
    value = value.translate(_INVISIBLE)
    value = "".join(
        " " if ch.isspace() else ch
        for ch in value
        if ch.isspace() or unicodedata.category(ch) not in ("Cc", "Cs", "Co")
    )
    return " ".join(value.split())


def clean_text(value: Any) -> str | None:
    """One line of text, or None when it says nothing."""
    value = _scalar(value)
    if value is None:
        return None
    if isinstance(value, float) and not math.isfinite(value):
        return None
    if isinstance(value, (datetime, date)):
        return value.isoformat()
    text = normalise_text(str(value))
    return None if text in _NULL_TEXT else text


_LABEL_MARK = re.compile(
    rf"(?:\s*\[\d{{1,2}}\]|\s*[{_DAGGERS}{_SUPERSCRIPTS}]+|(?<=[^\d\s])\s*\(\d{{1,2}}\)|\s+\((?:\d{{1,2}}|[a-h])\))+$"
)


def clean_label(value: Any) -> str | None:
    """A line-item or column label without its trailing footnote marks."""
    text = clean_text(value)
    if text is None:
        return None
    stripped = _LABEL_MARK.sub("", text.rstrip(" :")).rstrip(" :")
    return stripped or text


def _integral(value: float) -> int | float:
    """Whole amounts travel as JSON integers."""
    if value.is_integer() and abs(value) < 2**53:
        return int(value)
    return value


def parse_number(value: Any) -> int | float | None:
    """A number from a filing cell: ``$``, commas, ``(1,234)``, footnote marks.

    Percentages are not numbers here (see :func:`parse_percent`), and nothing is
    guessed: "1,23" or "about 5" are None.
    """
    value = _scalar(value)
    if value is None or isinstance(value, bool):
        return None
    if isinstance(value, int):
        return value
    if isinstance(value, float):
        return _integral(value) if math.isfinite(value) else None
    if isinstance(value, Decimal):
        if not value.is_finite():
            return None
        return int(value) if value == value.to_integral_value() else float(value)
    if not isinstance(value, str) or len(value) > _MAX_NUMBER_TEXT * 4:
        return None

    text = normalise_text(value).replace("−", "-")
    if len(text) > _MAX_NUMBER_TEXT or text.casefold() in _NULL_NUMBER:
        return None
    previous = None
    while text != previous:
        previous = text
        text = _TRAILING_MARK.sub("", text).rstrip()

    negative = False
    signed = False
    # Signs, brackets and currency symbols nest in any order: "-$5", "$ (5)".
    for _ in range(4):
        before = text
        if len(text) >= 2 and text[0] == "(" and text[-1] == ")":
            if signed:
                return None
            text, negative, signed = text[1:-1].strip(), True, True
        if text[:1] in ("-", "+"):
            if signed:
                return None
            negative, signed = text[0] == "-", True
            text = text[1:].strip()
        text = _CURRENCY.sub("", text).strip()
        if text == before:
            break

    if not _PLAIN_NUMBER.fullmatch(text):
        return None
    plain = text.replace(",", "")
    if plain.isdigit():
        number: int | float = int(plain)
    else:
        number = float(plain)
        if not math.isfinite(number):
            return None
        number = _integral(number)
    return -number if negative and number else number


def parse_int(value: Any) -> int | None:
    """A whole number, or None (2.5 is not a count)."""
    number = parse_number(value)
    return number if isinstance(number, int) else None


def parse_float(value: Any) -> float | None:
    number = parse_number(value)
    if number is None:
        return None
    try:
        return float(number)
    except OverflowError:
        return None


def parse_percent(
    value: Any, *, written: Literal["percent", "fraction"] = "percent"
) -> float | None:
    """A percentage as a fraction (25.3% -> 0.253).

    ``written`` says what a bare number means in the source; text with a ``%``
    is always a percentage.
    """
    value = _scalar(value)
    if isinstance(value, str):
        text = normalise_text(value)
        previous = None
        while text != previous:
            previous = text
            text = _TRAILING_MARK.sub("", text).rstrip()
        negative = text.startswith("(") and text.endswith(")")
        if negative:
            text = text[1:-1].strip()
        if text.endswith("%"):
            written = "percent"
            text = text[:-1].strip()
        elif text.casefold().endswith(" percent"):
            written = "percent"
            text = text[: -len(" percent")].strip()
        number = parse_number(text)
        if number is not None and negative:
            number = -abs(number)
    else:
        number = parse_number(value)
    if number is None:
        return None
    try:
        fraction = float(number) / 100 if written == "percent" else float(number)
    except OverflowError:
        return None
    return round(fraction, 12)


_TRUE = frozenset({"true", "yes", "y", "1", "x", "☒", "☑"})
_FALSE = frozenset({"false", "no", "n", "0", "☐"})


def parse_bool(value: Any) -> bool | None:
    value = _scalar(value)
    if isinstance(value, bool):
        return value
    if isinstance(value, (int, float)):
        return bool(value) if value in (0, 1) else None
    if isinstance(value, str):
        text = normalise_text(value).casefold()
        if text in _TRUE:
            return True
        if text in _FALSE:
            return False
    return None


_MONTHS = {
    name: number
    for number, names in enumerate(
        ("jan january", "feb february", "mar march", "apr april", "may", "jun june",
         "jul july", "aug august", "sep sept september", "oct october",
         "nov november", "dec december"),
        start=1,
    )
    for name in names.split()
}
_DATE_PATTERNS: tuple[tuple[re.Pattern[str], tuple[str, str, str]], ...] = (
    # XSD dates may carry a zone: 2026-09-26-05:00, 2026-09-26Z.
    (re.compile(r"(\d{4})-(\d{1,2})-(\d{1,2})(?:[T ].*|Z|[+-]\d{2}:?\d{2})?"), ("y", "m", "d")),
    (re.compile(r"(\d{4})(\d{2})(\d{2})"), ("y", "m", "d")),
    (re.compile(r"(\d{1,2})[/-](\d{1,2})[/-](\d{4})"), ("m", "d", "y")),
    (re.compile(r"([A-Za-z]{3,9})\.?\s+(\d{1,2})(?:st|nd|rd|th)?,?\s+(\d{4})"), ("m", "d", "y")),
    (re.compile(r"(\d{1,2})[\s-]([A-Za-z]{3,9})\.?[\s,-]\s*(\d{4})"), ("d", "m", "y")),
)


def to_date(value: Any) -> date | None:
    """A calendar date from any of the spellings filings use.

    Two-digit years and impossible dates are None.
    """
    value = _scalar(value)
    if isinstance(value, datetime):
        value = value.date()
    if isinstance(value, date):
        return value if 1800 <= value.year <= 2200 else None
    if not isinstance(value, str) or len(value) > 80:
        return None
    text = normalise_text(value)
    for pattern, order in _DATE_PATTERNS:
        match = pattern.fullmatch(text)
        if not match:
            continue
        parts = dict(zip(order, match.groups(), strict=True))
        month = parts["m"]
        if month.isalpha():
            number = _MONTHS.get(month.casefold())
            if number is None:
                return None
        else:
            number = int(month)
        try:
            result = date(int(parts["y"]), number, int(parts["d"]))
        except ValueError:
            return None
        return result if 1800 <= result.year <= 2200 else None
    return None


def parse_date(value: Any) -> str | None:
    """``YYYY-MM-DD`` or None."""
    result = to_date(value)
    return result.isoformat() if result else None


_DATETIME = re.compile(r"\d{4}-\d{2}-\d{2}[T ]\d{2}:\d{2}(:\d{2}(\.\d+)?)?(Z|[+-]\d{2}:?\d{2})?")
_COMPACT_DATETIME = re.compile(r"\d{14}")


def parse_datetime(value: Any) -> str | None:
    """ISO 8601 date and time. A zone is kept when the source gave one."""
    value = _scalar(value)
    if isinstance(value, datetime):
        moment = value
    elif isinstance(value, str):
        text = normalise_text(value)
        try:
            if _COMPACT_DATETIME.fullmatch(text):
                moment = datetime.strptime(text, "%Y%m%d%H%M%S")
            elif _DATETIME.fullmatch(text):
                moment = datetime.fromisoformat(text)
            else:
                return None
        except ValueError:
            return None
    else:
        return None
    if not 1800 <= moment.year <= 2200:
        return None
    if moment.utcoffset() is not None and moment.utcoffset() == timezone.utc.utcoffset(None):
        return moment.replace(tzinfo=None).isoformat(timespec="seconds") + "Z"
    return moment.isoformat(timespec="seconds")


def jsonable(value: Any) -> Any:
    """The last pass before the wire: no NaN, no numpy or pandas objects."""
    value = _scalar(value)
    if value is None or isinstance(value, (bool, str, int)):
        return value
    if isinstance(value, float):
        return float(value) if math.isfinite(value) else None
    if isinstance(value, Decimal):
        return parse_number(value)
    if isinstance(value, datetime):
        return parse_datetime(value)
    if isinstance(value, date):
        return value.isoformat()
    if isinstance(value, Mapping):
        return {str(key): jsonable(item) for key, item in value.items()}
    if isinstance(value, (list, tuple, set, frozenset)):
        return [jsonable(item) for item in value]
    raise TypeError(f"{type(value).__name__} cannot be sent")


def clean_markdown(text: Any) -> str:
    """Tidy prose: no control characters, no runs of blank lines."""
    if not isinstance(text, str):
        return ""
    text = text.replace("\r\n", "\n").replace("\r", "\n").translate(_INVISIBLE)
    text = "".join(
        ch for ch in text if ch in "\n\t" or unicodedata.category(ch) not in ("Cc", "Cs", "Co")
    )
    lines = [line.rstrip() for line in text.split("\n")]
    return re.sub(r"\n{3,}", "\n\n", "\n".join(lines)).strip()
