"""Fiscal years and quarters from a period's own dates.

SEC's ``fy`` and ``fp`` describe the filing a fact came in, not the period it
covers, so they are never used. The calendar is built from the year ends the
company's annual reports actually show; the year end in its submissions record
(``MMDD``) only fills in what has not been reported yet.
"""

from __future__ import annotations

from collections import Counter
from collections.abc import Iterable
from dataclasses import dataclass
from datetime import date, timedelta
from typing import Literal

PeriodKind = Literal["instant", "quarter", "half", "nine_months", "annual", "transition", "other"]

#: Durations in days, wide enough for 52/53-week years and for companies whose
#: quarters run 12/12/12/16 or 16/12/12/12 weeks.
QUARTER_DAYS = (75, 120)
HALF_DAYS = (150, 215)
NINE_MONTH_DAYS = (235, 300)
ANNUAL_DAYS = (345, 385)

#: How far a period may end from its nominal year end and still belong to it.
_END_SLACK = 7
_DAYS_PER_QUARTER = 91.31

ANNUAL_FORMS = frozenset({"10-K", "10-KT", "10-K405", "10-KSB", "20-F", "40-F"})
TRANSITION_FORMS = frozenset({"10-KT", "10-QT"})


def days(start: date, end: date) -> int:
    """Length of a period, counting both ends."""
    return (end - start).days + 1


def _within(value: int, bounds: tuple[int, int]) -> bool:
    return bounds[0] <= value <= bounds[1]


def parse_fye(fye: str | None) -> tuple[int, int] | None:
    """``"0926"`` (or ``"--09-26"``) as ``(month, day)``."""
    digits = "".join(ch for ch in str(fye or "") if ch.isdigit())
    if len(digits) != 4:
        return None
    month, day = int(digits[:2]), int(digits[2:])
    try:
        date(2000, month, day)
    except ValueError:
        return None
    return month, day


def _month_end(day: date) -> bool:
    return (day + timedelta(days=1)).month != day.month


def _in_year(year: int, month: int, day: int) -> date:
    """The given month and day in ``year``; February 29 falls back to the 28th."""
    try:
        return date(year, month, day)
    except ValueError:
        return date(year, month, day - 1)


def _shift_year(end: date, years: int) -> date:
    moved = _in_year(end.year + years, end.month, end.day)
    if _month_end(end):
        following = date(moved.year + (moved.month == 12), moved.month % 12 + 1, 1)
        return following - timedelta(days=1)
    return moved


def year_label(end: date) -> int:
    """The fiscal year a year end names.

    52/53-week years drift into the first days of January; those still belong to
    the year they spent.
    """
    return end.year - 1 if end.month == 1 and end.day <= 7 else end.year


@dataclass(frozen=True)
class FiscalYear:
    year: int
    start: date
    end: date
    #: A stub left by a change of year end.
    transition: bool = False

    @property
    def key(self) -> str:
        return f"{'TP' if self.transition else 'FY'}{self.year}"


@dataclass(frozen=True)
class Period:
    kind: PeriodKind
    year: FiscalYear
    #: The quarter the period ends in, 1 to 4.
    quarter: int
    start: date | None
    end: date

    @property
    def fiscal_year(self) -> int:
        return self.year.year

    @property
    def at_year_end(self) -> bool:
        return abs((self.end - self.year.end).days) <= _END_SLACK

    @property
    def key(self) -> str:
        """``FY2026``, ``TP2024``, ``FY2026Q3``, ``FY2026H1``, ``FY2026M9``."""
        match self.kind:
            case "annual" | "transition":
                return self.year.key
            case "quarter":
                return f"{self.year.key}Q{self.quarter}"
            case "half":
                return f"{self.year.key}H1"
            case "nine_months":
                return f"{self.year.key}M9"
            case "instant":
                return self.year.key if self.at_year_end else f"{self.year.key}Q{self.quarter}"
            case _:
                return f"{self.start}..{self.end}"


class FiscalCalendar:
    """One company's fiscal years.

    ``year_ends`` are the observed last days of fiscal years (the periods of its
    annual reports); ``transition_ends`` the last days of transition periods.
    ``fye`` is the submissions record's ``MMDD``.
    """

    def __init__(
        self,
        fye: str | None = None,
        year_ends: Iterable[date] = (),
        transition_ends: Iterable[date] = (),
    ) -> None:
        self.fye = parse_fye(fye)
        self._transitions = set(transition_ends)
        self._ends: list[date] = []
        for end in sorted({*year_ends, *self._transitions}):
            # Two filings may date the same year end a few days apart.
            if self._ends and (end - self._ends[-1]).days <= 2 * _END_SLACK:
                self._ends[-1] = end
            else:
                self._ends.append(end)
        self._fill_gaps()

    @classmethod
    def from_periods(
        cls, fye: str | None, periods: Iterable[tuple[date | None, date, str]]
    ) -> FiscalCalendar:
        """Build from ``(start, end, form)`` of a company's duration facts.

        Only annual reports name year ends, and only when several facts agree:
        a 10-K also carries odd twelve-month windows (pension and award dates),
        and a 10-Q may report trailing twelve months.
        """
        annual: Counter[date] = Counter()
        transition: Counter[date] = Counter()
        for start, end, form in periods:
            if start is None:
                continue
            base = (form or "").upper().removesuffix("/A")
            length = days(start, end)
            if base in TRANSITION_FORMS and 20 <= length < ANNUAL_DAYS[0]:
                transition[end] += 1
            elif base in ANNUAL_FORMS and _within(length, ANNUAL_DAYS):
                annual[end] += 1
        ends: set[date] = set()
        if annual:
            most = max(annual.values())
            ends = {end for end, count in annual.items() if count >= min(3, most)}
        stubs: set[date] = set()
        if transition:
            most = max(transition.values())
            stubs = {end for end, count in transition.items() if count >= min(3, most)}
            # A 10-QT's quarters are not the transition period; its last day is.
            stubs = {
                e for e in stubs if not any(timedelta(0) < o - e < timedelta(120) for o in stubs)
            }
        return cls(fye, ends, stubs)

    @property
    def year_ends(self) -> list[date]:
        return list(self._ends)

    def _fill_gaps(self) -> None:
        filled: list[date] = []
        for end in self._ends:
            if filled and (end - filled[-1]).days > 545:
                missing: list[date] = []
                step = _shift_year(end, -1)
                while (step - filled[-1]).days > 180:
                    missing.append(step)
                    step = _shift_year(step, -1)
                filled.extend(reversed(missing))
            filled.append(end)
        self._ends = filled

    def _nominal(self, near: date) -> date:
        month, day = self.fye or (12, 31)
        candidates = [_in_year(near.year + offset, month, day) for offset in (-1, 0, 1)]
        return next(c for c in candidates if (c + timedelta(days=_END_SLACK)) >= near)

    def _next_end(self, last: date) -> date:
        anniversary = _shift_year(last, 1)
        if self.fye is None:
            return anniversary
        # A declared year end far from the last one seen means it was changed.
        month, day = self.fye
        drift = min(
            abs((_in_year(last.year + offset, month, day) - last).days) for offset in (-1, 0, 1)
        )
        if drift <= 2 * _END_SLACK:
            return anniversary
        later = (_in_year(last.year + offset, month, day) for offset in (0, 1, 2))
        return next(c for c in later if (c - last).days > 2 * _END_SLACK)

    def year_for(self, day: date) -> FiscalYear:
        """The fiscal year a period ending on ``day`` belongs to."""
        slack = timedelta(days=_END_SLACK)
        ends = list(self._ends) or [self._nominal(day)]
        while ends[-1] + slack < day:
            ends.append(self._next_end(ends[-1]))
        while _shift_year(ends[0], -1) + slack >= day:
            ends.insert(0, _shift_year(ends[0], -1))
        index = next(i for i, end in enumerate(ends) if end + slack >= day)
        end = ends[index]
        previous = ends[index - 1] if index else _shift_year(end, -1)
        start = previous + timedelta(days=1)
        transition = end in self._transitions or days(start, end) < ANNUAL_DAYS[0] - 2 * _END_SLACK
        if days(start, end) > ANNUAL_DAYS[1] + 2 * _END_SLACK:
            start = _shift_year(end, -1) + timedelta(days=1)
        return FiscalYear(year_label(end), start, end, transition)

    def label(self, start: date | None, end: date) -> Period:
        """Name a period: its kind, fiscal year and quarter."""
        year = self.year_for(end)
        elapsed = days(year.start, end)
        quarter = min(4, max(1, round(elapsed / _DAYS_PER_QUARTER)))
        if start is None:
            return Period("instant", year, quarter, None, end)
        length = days(start, end)
        kind: PeriodKind = "other"
        at_end = abs((end - year.end).days) <= _END_SLACK
        from_start = abs((start - year.start).days) <= _END_SLACK
        if year.transition and at_end and from_start:
            kind = "transition"
        elif _within(length, ANNUAL_DAYS):
            # Twelve months ending mid-year is a trailing figure, not a year.
            kind = "annual" if at_end else "other"
        elif _within(length, QUARTER_DAYS):
            kind = "quarter"
        elif _within(length, HALF_DAYS) and from_start:
            kind = "half"
        elif _within(length, NINE_MONTH_DAYS) and from_start:
            kind = "nine_months"
        return Period(kind, year, quarter, start, end)
