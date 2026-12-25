"""Scale errors in filings: values entered in thousands or millions too many.

A suspect value is flagged and left as filed. The one conversion made here is
for 13F values, where the unit is a known rule rather than a guess.
"""

from __future__ import annotations

import math
import statistics
from collections.abc import Sequence
from datetime import date

#: From this filing date 13F values are dollars; before it, thousands.
THIRTEENF_DOLLARS_FROM = date(2023, 1, 3)


def scale_slips(values: Sequence[int | float | None]) -> list[int]:
    """Indexes of values about 10^3 or 10^6 away from their neighbours.

    ``values`` run in period order. The neighbours must agree among themselves,
    otherwise a company that really did grow a thousandfold would be flagged.
    """
    present = [(i, abs(v)) for i, v in enumerate(values) if v]
    suspects = []
    for position, (index, value) in enumerate(present):
        nearby = present[max(0, position - 2) : position] + present[position + 1 : position + 3]
        around = [v for _, v in nearby]
        if len(around) < 2:
            continue
        middle = statistics.median(around)
        agreeing = [v for v in around if middle / 5 <= v <= middle * 5]
        if len(agreeing) < 2:
            continue
        distance = abs(math.log10(value / statistics.median(agreeing)))
        if any(abs(distance - power) <= 0.3 for power in (3, 6)):
            suspects.append(index)
    return suspects


def far_from_usual(values: Sequence[float]) -> list[int]:
    """Indexes of values about 10^3 or 10^6 away from the median of them all.

    For one company's share counts on one basis: a whole run of filings tagged
    in thousands outvotes its neighbours, but not the company's history.
    """
    positive = [v for v in values if v > 0]
    if len(positive) < 4:
        return []
    usual = statistics.median(positive)
    return [
        index
        for index, value in enumerate(values)
        if value > 0 and any(abs(abs(math.log10(value / usual)) - p) <= 0.5 for p in (3, 6))
    ]


def thirteenf_factor(
    values: Sequence[float | None],
    shares: Sequence[float | None],
    filed: date,
) -> int:
    """1000 when a 13F's values are in thousands, else 1.

    ``values`` are exactly as filed; ``shares`` are share counts, with None for
    holdings given as principal amounts. The typical value per share settles
    the late filers still using thousands, and the early ones using dollars.

    edgartools' ``ThirteenF`` already converts: pass it raw XML values only.
    """
    prices = [v / s for v, s in zip(values, shares, strict=True) if v and s and v > 0 and s > 0]
    typical = statistics.median(prices) if prices else None
    if filed < THIRTEENF_DOLLARS_FROM:
        # In thousands a share is worth its price / 1000: well under 5.
        return 1 if typical is not None and typical > 5 else 1000
    return 1000 if len(prices) >= 3 and typical is not None and typical < 1 else 1
