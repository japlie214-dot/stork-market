"""One value per fact, with restatements kept.

Facts that share a concept, unit, period and dimensions are the same fact,
however many filings repeat it. The latest filing wins; when it changed the
number the result says so and keeps what was first reported.
"""

from __future__ import annotations

import math
from collections.abc import Iterable
from dataclasses import dataclass, replace
from datetime import date
from typing import Any

from rustbar_edgar.clean.values import clean_text, parse_number, to_date


@dataclass(frozen=True)
class Fact:
    concept: str
    value: int | float | str | None
    end: date
    #: None for an instant.
    start: date | None = None
    unit: str = ""
    dims: tuple[tuple[str, str], ...] = ()
    accession: str = ""
    form: str = ""
    filed: date | None = None
    #: XBRL precision: -6 means rounded to millions.
    decimals: int | None = None
    label: str = ""
    flags: tuple[str, ...] = ()

    @property
    def key(self) -> tuple[str, str, date | None, date, tuple[tuple[str, str], ...]]:
        return (self.concept, self.unit, self.start, self.end, tuple(sorted(self.dims)))


@dataclass(frozen=True)
class Resolved:
    """The value to show, and where it came from."""

    fact: Fact
    first: Fact
    restated: bool
    accessions: tuple[str, ...]

    @property
    def value(self) -> int | float | str | None:
        return self.fact.value

    @property
    def flags(self) -> tuple[str, ...]:
        return (*self.fact.flags, "restated") if self.restated else self.fact.flags


@dataclass
class DedupeStats:
    #: Repeats folded into another fact.
    collapsed: int = 0
    restated: int = 0
    #: One filing stating two different numbers for the same fact.
    conflicting: int = 0


def _rounding_unit(value: float, decimals: int | None) -> float:
    """The unit a number was rounded to."""
    if decimals is not None:
        return 10.0**-decimals if -12 <= decimals <= 12 else 0.0
    if not value or value != int(value):
        return 0.0
    unit, whole = 1, abs(int(value))
    while whole % (unit * 10) == 0:
        unit *= 10
    # Without stated precision, trailing zeros only explain a small difference.
    return float(unit) if unit <= abs(value) * 0.005 else 0.0


def same_number(a: Fact, b: Fact) -> bool:
    """Equal, or one is the other rounded more coarsely."""
    if a.value == b.value:
        return True
    if not isinstance(a.value, (int, float)) or not isinstance(b.value, (int, float)):
        return False
    if math.isclose(a.value, b.value, rel_tol=1e-9, abs_tol=0.0):
        return True
    unit = max(_rounding_unit(a.value, a.decimals), _rounding_unit(b.value, b.decimals))
    return unit > 0 and abs(a.value - b.value) <= unit / 2 * (1 + 1e-9)


def _order(fact: Fact) -> tuple[date, bool, str]:
    return (fact.filed or date.min, fact.form.endswith("/A"), fact.accession)


def _precision(fact: Fact) -> float:
    if isinstance(fact.value, (int, float)):
        return -_rounding_unit(fact.value, fact.decimals)
    return 0.0


def dedupe(facts: Iterable[Fact]) -> tuple[list[Resolved], DedupeStats]:
    """Collapse repeats and restatements, keeping the order facts first appear."""
    groups: dict[object, list[Fact]] = {}
    for fact in facts:
        groups.setdefault(fact.key, []).append(fact)

    stats = DedupeStats()
    resolved: list[Resolved] = []
    for group in groups.values():
        stats.collapsed += len(group) - 1
        stated = [f for f in group if f.value is not None] or group

        # One statement per filing: its most precise.
        filings: dict[tuple[str, date | None], list[Fact]] = {}
        for fact in stated:
            filings.setdefault((fact.accession, fact.filed), []).append(fact)
        per_filing: list[Fact] = []
        for same in filings.values():
            best = max(same, key=_precision)
            if any(not same_number(best, other) for other in same):
                stats.conflicting += 1
                best = replace(best, flags=(*best.flags, "conflicting"))
            per_filing.append(best)
        per_filing.sort(key=_order)

        first, latest = per_filing[0], per_filing[-1]
        restated = not same_number(first, latest)
        # A later filing that only rounds harder keeps the finer number.
        agreeing = [f for f in per_filing if same_number(f, latest)]
        finest = max(agreeing, key=lambda f: (_precision(f), _order(f)))
        shown = replace(latest, value=finest.value, decimals=finest.decimals)
        stats.restated += restated
        accessions = tuple(dict.fromkeys(f.accession for f in per_filing if f.accession))
        resolved.append(Resolved(shown, first, restated, accessions))
    return resolved, stats


def from_entity_fact(fact: Any) -> Fact | None:
    """Convert an edgartools ``FinancialFact``; None when it has no usable period."""
    end = to_date(getattr(fact, "period_end", None))
    if end is None:
        return None
    start = None
    if getattr(fact, "period_type", "") == "duration":
        start = to_date(getattr(fact, "period_start", None))
        if start is None or start > end:
            return None
    numeric = getattr(fact, "numeric_value", None)
    value: int | float | str | None = parse_number(numeric)
    if value is None:
        value = parse_number(fact.value)
    if value is None:
        value = clean_text(fact.value)
    dims = getattr(fact, "dimensions", None) or {}
    return Fact(
        concept=fact.concept,
        value=value,
        end=end,
        start=start,
        unit=fact.unit or "",
        dims=tuple(sorted((str(k), str(v)) for k, v in dims.items())),
        accession=fact.accession or "",
        form=fact.form_type or "",
        filed=to_date(fact.filing_date),
        label=fact.label or "",
    )


def subtotals(amounts: dict[str, float]) -> set[str]:
    """Members that are the sum of others on the same axis (Products over iPhone, Mac...)."""
    found: set[str] = set()
    for member, total in amounts.items():
        parts = [v for m, v in amounts.items() if m != member and 0 < v < total]
        if len(parts) < 2 or len(parts) > 14:
            continue
        # Every sum some of the parts make, as far as the total.
        within = 1e-9 * abs(total)
        sums: set[float] = {0}
        for part in sorted(parts, reverse=True):
            sums |= {s + part for s in sums if s + part <= total + within}
        if total in sums or any(abs(s - total) <= within for s in sums):
            found.add(member)
    return found
