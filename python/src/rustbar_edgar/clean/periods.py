"""Three-month quarters and trailing twelve months.

Filings report year-to-date amounts, so most quarters come from subtraction:
half year less first quarter, year less nine months. Only additive amounts may
be subtracted. Averages are recomputed by weighting with days, per-share values
from their parts, and anything that cannot be recomputed stays missing.
"""

from __future__ import annotations

from collections.abc import Iterable, Iterator, Mapping
from dataclasses import dataclass, replace
from datetime import date, timedelta

from rustbar_edgar.clean.calendar import QUARTER_DAYS, FiscalCalendar, days

#: ``(fiscal year, quarter)``; a transition period's quarters carry its year.
type QuarterKey = tuple[int, int]

#: Start dates of one year-to-date chain may differ by this much between filings.
_START_SLACK = 6


@dataclass(frozen=True)
class Amount:
    value: int | float | None
    end: date
    start: date | None = None
    sources: tuple[str, ...] = ()
    flags: tuple[str, ...] = ()


def _union(*groups: Iterable[str]) -> tuple[str, ...]:
    return tuple(dict.fromkeys(item for group in groups for item in group))


def _number(value: float) -> int | float:
    value = round(value, 6)
    return int(value) if float(value).is_integer() else value


def _place(value: float) -> int:
    """The power of ten a figure is rounded to; 0 for zero and fractions."""
    if not value or not float(value).is_integer():
        return 0
    number, place = abs(int(value)), 1
    while number % (place * 10) == 0:
        place *= 10
    return place


def _rounded_from(shown: float, exact: float, longer: float, shorter: float) -> bool:
    """Whether ``shown`` is ``exact`` rounded far more coarsely than the accounts are.

    Notes tag "paid $6.0 billion" as a three-month fact; the cash flow statement
    gives only year-to-date amounts, and their difference is the real quarter.
    """
    place = _place(shown)
    accounts = max(_place(longer), _place(shorter), 1)
    return place >= 100 * accounts and shown != exact and abs(shown - exact) <= place / 2


def _is_quarter(length: int) -> bool:
    return QUARTER_DAYS[0] <= length <= QUARTER_DAYS[1]


def _usable(durations: Iterable[Amount]) -> list[Amount]:
    return [
        a for a in durations if a.value is not None and a.start is not None and a.start <= a.end
    ]


def _chains(durations: list[Amount]) -> list[list[Amount]]:
    """Group durations that start together, each sorted by where it ends."""
    chains: list[list[Amount]] = []
    anchor: date | None = None
    for item in sorted(durations, key=lambda a: (a.start, a.end)):
        assert item.start is not None
        if anchor is None or (item.start - anchor).days > _START_SLACK:
            chains.append([])
            anchor = item.start
        chains[-1].append(item)
    return [sorted(chain, key=lambda a: a.end) for chain in chains]


def _key(calendar: FiscalCalendar, start: date, end: date) -> QuarterKey:
    period = calendar.label(start, end)
    return (period.fiscal_year, period.quarter)


def _direct(durations: list[Amount], calendar: FiscalCalendar) -> dict[QuarterKey, Amount]:
    found: dict[QuarterKey, Amount] = {}
    for item in sorted(durations, key=lambda a: a.end):
        assert item.start is not None
        if _is_quarter(days(item.start, item.end)):
            found[_key(calendar, item.start, item.end)] = item
    return found


def _ytd_pairs(durations: list[Amount]) -> Iterator[tuple[Amount, Amount]]:
    """``(shorter, longer)`` year-to-date amounts one quarter apart."""
    for chain in _chains(durations):
        for index, longer in enumerate(chain):
            for shorter in reversed(chain[:index]):
                if _is_quarter((longer.end - shorter.end).days):
                    yield shorter, longer
                    break


def flow_quarters(
    durations: Iterable[Amount], calendar: FiscalCalendar
) -> dict[QuarterKey, Amount]:
    """Quarters of an additive amount (revenue, cash flow).

    Reported ones win, unless they are only a rounded retelling of the difference.
    """
    usable = _usable(durations)
    quarters = _direct(usable, calendar)

    for shorter, longer in _ytd_pairs(usable):
        start = shorter.end + timedelta(days=1)
        key = _key(calendar, start, longer.end)
        assert longer.value is not None and shorter.value is not None
        told = quarters.get(key)
        if told is None or (
            told.value is not None
            and _rounded_from(told.value, longer.value - shorter.value, longer.value, shorter.value)
        ):
            quarters[key] = Amount(
                _number(longer.value - shorter.value),
                longer.end,
                start,
                _union(longer.sources, shorter.sources),
                _union(longer.flags, shorter.flags, ("derived",)),
            )

    # A year and three of its quarters give the fourth, even without the YTD.
    for year in usable:
        assert year.start is not None and year.value is not None
        if calendar.label(year.start, year.end).kind != "annual":
            continue
        low = year.start - timedelta(days=_START_SLACK)
        high = year.end + timedelta(days=_START_SLACK)
        inside = sorted(
            (q for q in quarters.values() if q.start and q.start >= low and q.end <= high),
            key=lambda q: q.end,
        )
        if len(inside) != 3:
            continue
        # The stretches of the year no quarter covers: there must be exactly one.
        gaps: list[tuple[date, date]] = []
        covered = year.start - timedelta(days=1)
        for quarter in inside:
            assert quarter.start is not None
            if (quarter.start - covered).days - 1 > _START_SLACK:
                gaps.append((covered + timedelta(days=1), quarter.start - timedelta(days=1)))
            covered = quarter.end
        if (year.end - covered).days > _START_SLACK:
            gaps.append((covered + timedelta(days=1), year.end))
        if len(gaps) != 1 or not _is_quarter(days(*gaps[0])):
            continue
        start, end = gaps[0]
        key = _key(calendar, start, end)
        if key in quarters:
            continue
        quarters[key] = Amount(
            _number(year.value - sum(q.value for q in inside if q.value is not None)),
            end,
            start,
            _union(year.sources, *(q.sources for q in inside)),
            _union(year.flags, *(q.flags for q in inside), ("derived",)),
        )
    return quarters


def average_quarters(
    durations: Iterable[Amount], calendar: FiscalCalendar
) -> dict[QuarterKey, Amount]:
    """Quarters of an average (weighted shares), recomputed by day weighting.

    A recomputed average far from the year-to-date average it came from means
    the two are not on the same basis, so it is left out.
    """
    usable = _usable(durations)
    quarters = _direct(usable, calendar)
    for shorter, longer in _ytd_pairs(usable):
        start = shorter.end + timedelta(days=1)
        key = _key(calendar, start, longer.end)
        if key in quarters:
            continue
        assert longer.start is not None and shorter.start is not None
        assert longer.value is not None and shorter.value is not None
        long_days = days(longer.start, longer.end)
        short_days = days(shorter.start, shorter.end)
        if long_days <= short_days:
            continue
        value = (longer.value * long_days - shorter.value * short_days) / (long_days - short_days)
        if value <= 0 or abs(value - longer.value) > 0.25 * abs(longer.value):
            continue
        quarters[key] = Amount(
            round(value) if isinstance(longer.value, int) else _number(value),
            longer.end,
            start,
            _union(longer.sources, shorter.sources),
            _union(longer.flags, shorter.flags, ("derived", "recomputed")),
        )
    return quarters


def per_share(
    reported: Iterable[Amount],
    calendar: FiscalCalendar,
    earnings: Mapping[QuarterKey, Amount],
    shares: Mapping[QuarterKey, Amount],
) -> dict[QuarterKey, Amount]:
    """Quarters of a per-share value: as reported, else earnings over shares."""
    quarters = _direct(_usable(reported), calendar)
    for key, top in earnings.items():
        bottom = shares.get(key)
        if key in quarters or top.value is None or bottom is None or not bottom.value:
            continue
        if "suspect" in bottom.flags:  # no figure is better than one a thousand times off
            continue
        quarters[key] = Amount(
            round(top.value / bottom.value, 4),
            top.end,
            top.start,
            _union(top.sources, bottom.sources),
            _union(top.flags, bottom.flags, ("derived", "recomputed")),
        )
    return quarters


def _adjacent(earlier: Amount, later: Amount) -> bool:
    if later.start is None:
        return _is_quarter((later.end - earlier.end).days)
    return abs((later.start - earlier.end).days - 1) <= _START_SLACK


def _four(quarters: Mapping[QuarterKey, Amount], key: QuarterKey) -> list[Amount] | None:
    ordered = sorted(quarters.items(), key=lambda item: item[1].end)
    index = next((i for i, (k, _) in enumerate(ordered) if k == key), None)
    if index is None or index < 3:
        return None
    window = [amount for _, amount in ordered[index - 3 : index + 1]]
    if any(a.value is None for a in window):
        return None
    if not all(_adjacent(a, b) for a, b in zip(window, window[1:])):
        return None
    return window


def _trailing(window: list[Amount], value: int | float) -> Amount:
    return Amount(
        value,
        window[-1].end,
        window[0].start,
        _union(*(a.sources for a in window)),
        _union(*(a.flags for a in window)),
    )


def ttm(quarters: Mapping[QuarterKey, Amount], key: QuarterKey) -> Amount | None:
    """The sum of the four consecutive quarters ending at ``key``, or nothing."""
    window = _four(quarters, key)
    if window is None:
        return None
    return _trailing(window, _number(sum(a.value for a in window if a.value is not None)))


def ttm_average(quarters: Mapping[QuarterKey, Amount], key: QuarterKey) -> Amount | None:
    """The day-weighted average over the same four quarters."""
    window = _four(quarters, key)
    if window is None or any(a.start is None for a in window):
        return None
    weights = [days(a.start, a.end) for a in window if a.start is not None]
    total = sum(a.value * w for a, w in zip(window, weights) if a.value is not None)
    value = total / sum(weights)
    whole = all(isinstance(a.value, int) for a in window)
    return _trailing(window, round(value) if whole else _number(value))


def ttm_per_share(
    earnings: Mapping[QuarterKey, Amount],
    shares: Mapping[QuarterKey, Amount],
    key: QuarterKey,
) -> Amount | None:
    """Trailing earnings over average shares; never a sum of per-share values."""
    top, bottom = ttm(earnings, key), ttm_average(shares, key)
    if top is None or bottom is None or top.value is None or not bottom.value:
        return None
    if "suspect" in bottom.flags:
        return None
    return replace(
        top,
        value=round(top.value / bottom.value, 4),
        sources=_union(top.sources, bottom.sources),
        flags=_union(top.flags, bottom.flags, ("derived", "recomputed")),
    )


def latest_quarter(quarters: Mapping[QuarterKey, Amount]) -> QuarterKey | None:
    return max(quarters, key=lambda k: quarters[k].end, default=None)
