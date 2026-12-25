"""Put share counts and per-share values on today's basis.

A filing states share figures on the basis in force when it was filed. A value
filed before a split is converted; one filed after it already is converted by
the company. So adjust by *filing* date, and do it before de-duplicating, or
every split comparative looks like a restatement.
"""

from __future__ import annotations

import math
from collections.abc import Iterable
from dataclasses import dataclass, replace
from datetime import date, timedelta
from typing import Literal

from rustbar_edgar.clean.facts import Fact

ShareKind = Literal["shares", "per_share"]

#: Share multipliers seen in real splits, forward and reverse.
_RATIOS = (1.25, 1.5, 2, 2.5, 3, 4, 5, 6, 7, 8, 10, 12, 15, 20, 25, 30, 40, 50, 100)
_CANDIDATES = (*_RATIOS, *(1 / r for r in _RATIOS), 0.75, 4 / 3)


@dataclass(frozen=True)
class Split:
    #: Filings dated before this are on the old basis.
    date: date
    #: New shares per old share: 4 for 4-for-1, 0.1 for a 1-for-10 reverse.
    ratio: float


def factor(filed: date | None, splits: Iterable[Split]) -> float:
    """What to multiply a share count filed on ``filed`` by (divide per-share)."""
    if filed is None:
        return 1.0
    return math.prod(s.ratio for s in splits if s.date > filed)


def adjust_value(
    value: int | float | None, kind: ShareKind, filed: date | None, splits: Iterable[Split]
) -> tuple[int | float | None, bool]:
    """``(value on today's basis, whether it changed)``."""
    ratio = factor(filed, splits)
    if value is None or math.isclose(ratio, 1.0):
        return value, False
    if kind == "shares":
        result = value * ratio
        return (round(result) if isinstance(value, int) else round(result, 4)), True
    return round(value / ratio, 4), True


def share_kind(unit: str) -> ShareKind | None:
    """``shares``, ``USD/shares`` or neither."""
    unit = unit.casefold().replace(" per ", "/")
    if unit in ("shares", "share"):
        return "shares"
    if unit.endswith(("/shares", "/share")):
        return "per_share"
    return None


def adjust_facts(facts: Iterable[Fact], splits: Iterable[Split]) -> tuple[list[Fact], int]:
    """Adjust share and per-share facts, flagged ``split_adjusted``."""
    splits = list(splits)
    out: list[Fact] = []
    changed = 0
    for fact in facts:
        kind = share_kind(fact.unit)
        if kind and isinstance(fact.value, (int, float)):
            value, adjusted = adjust_value(fact.value, kind, fact.filed, splits)
            if adjusted:
                changed += 1
                # The stated precision belonged to the old figure.
                fact = replace(
                    fact, value=value, decimals=None, flags=(*fact.flags, "split_adjusted")
                )
        out.append(fact)
    return out, changed


def _snap(ratio: float) -> float | None:
    """The split ratio a restatement implies, if it implies one."""
    best = min(_CANDIDATES, key=lambda c: abs(ratio / c - 1))
    return best if abs(ratio / best - 1) <= 0.005 else None


def find_splits(
    share_facts: Iterable[Fact], ratio_facts: Iterable[tuple[date, float]] = ()
) -> list[Split]:
    """Splits shown by a company's own filings.

    ``share_facts`` are share *counts* as filed (weighted average shares are
    best): a later filing that states the same period at a clean multiple has
    split in between. ``ratio_facts`` are ``(date, value)`` of
    ``StockholdersEquityNoteStockSplitConversionRatio1``; they date a split, and
    are trusted on their own when no restatement contradicts them.
    """
    periods: dict[object, list[Fact]] = {}
    for fact in share_facts:
        if fact.filed and isinstance(fact.value, (int, float)) and fact.value > 0:
            periods.setdefault(fact.key, []).append(fact)

    # ratio -> [(after, by)]: the split happened in that window of filing dates.
    evidence: list[tuple[float, date, date]] = []
    for group in periods.values():
        group.sort(key=lambda f: (f.filed, f.accession))
        for earlier, later in zip(group, group[1:]):
            assert earlier.filed and later.filed
            assert isinstance(earlier.value, (int, float)) and isinstance(later.value, (int, float))
            ratio = _snap(later.value / earlier.value)
            if ratio is not None and later.filed > earlier.filed:
                evidence.append((ratio, earlier.filed, later.filed))

    windows: list[list] = []  # [ratio, after, by, count]
    for ratio, after, by in sorted(evidence, key=lambda e: (e[1], e[2])):
        for window in windows:
            if math.isclose(window[0], ratio) and after < window[2] and by > window[1]:
                window[1], window[2] = max(window[1], after), min(window[2], by)
                window[3] += 1
                break
        else:
            windows.append([ratio, after, by, 1])

    stated = sorted((day, value) for day, value in ratio_facts if value > 0 and value != 1)
    used: set[int] = set()
    splits: list[Split] = []
    for ratio, after, by, _ in windows:
        day = by
        for index, (when, value) in enumerate(stated):
            agrees = math.isclose(value, ratio, rel_tol=0.005) or math.isclose(
                value, 1 / ratio, rel_tol=0.005
            )
            if agrees and after - timedelta(days=92) <= when <= by:
                used.add(index)
                day = max(when, after + timedelta(days=1))
        splits.append(Split(day, ratio))

    for index, (when, value) in enumerate(stated):
        near = any(abs((when - s.date).days) <= 200 for s in splits)
        if index not in used and not near:
            splits.append(Split(when, value))
    return sorted(splits, key=lambda s: s.date)
