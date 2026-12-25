"""Accounting identities. Failures are shown, never hidden or repaired."""

from __future__ import annotations

from collections.abc import Iterable, Mapping, Sequence
from dataclasses import dataclass
from typing import Any

from rustbar_edgar.clean.values import parse_number


@dataclass(frozen=True)
class Identity:
    """``total = sum(sign * column)`` over one row of a dataset."""

    name: str
    total: str
    #: ``(column key, sign)``.
    terms: tuple[tuple[str, int], ...]
    #: Terms that count as zero when the company does not report them.
    optional: tuple[str, ...] = ()


#: Identities on the standard column keys of the three statements.
STANDARD = (
    Identity("assets = liabilities + equity", "total_assets", (("total_liabilities_and_equity", 1),)),
    Identity(
        "liabilities + equity = total",
        "total_liabilities_and_equity",
        (
            ("total_liabilities", 1),
            ("total_equity", 1),
            ("temporary_equity", 1),
        ),
        optional=("temporary_equity",),
    ),
    Identity("gross profit = revenue - cost of revenue", "gross_profit",
             (("revenue", 1), ("cost_of_revenue", -1))),
    Identity(
        "cash roll-forward",
        "cash_end",
        (("cash_beginning", 1), ("net_change_in_cash", 1)),
    ),
)


def reporting_unit(values: Iterable[float]) -> int:
    """The unit a statement was rounded to: ones, thousands or millions."""
    wholes = [abs(int(v)) for v in values if v and float(v).is_integer()]
    if not wholes:
        return 1
    for unit in (1_000_000, 1_000):
        if all(v % unit == 0 for v in wholes):
            return unit
    return 1


def identity(
    name: str, row: str, total: Any, parts: Sequence[tuple[int, Any]]
) -> dict[str, object] | None:
    """One check, or None when a figure it needs is missing.

    Each rounded figure may be half a unit out, so that much is allowed.
    """
    left = parse_number(total)
    signed = [(sign, parse_number(value)) for sign, value in parts]
    if left is None or not signed or any(value is None for _, value in signed):
        return None
    right = sum(sign * value for sign, value in signed)  # type: ignore[operator]
    difference = round(left - right, 6)
    values = [left, *(value for _, value in signed)]
    unit = reporting_unit(values)  # type: ignore[arg-type]
    allowed = max(unit * len(values) / 2, abs(left) * 1e-9, 0.01)
    if float(difference).is_integer():
        difference = int(difference)
    return {"name": name, "row": row, "ok": abs(difference) <= allowed, "difference": difference}


def check_row(
    row: str, values: Mapping[str, Any], identities: Iterable[Identity] = STANDARD
) -> list[dict[str, object]]:
    """Every identity whose figures this row has."""
    results = []
    for rule in identities:
        parts = []
        for key, sign in rule.terms:
            value = values.get(key)
            if value is None and key in rule.optional:
                value = 0
            parts.append((sign, value))
        result = identity(rule.name, row, values.get(rule.total), parts)
        if result:
            results.append(result)
    return results
