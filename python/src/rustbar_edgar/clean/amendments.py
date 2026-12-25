"""Amendments replace what they amend, for that content only."""

from __future__ import annotations

from collections.abc import Callable, Hashable, Iterable
from datetime import date


def is_amendment(form: str | None) -> bool:
    return (form or "").strip().upper().endswith("/A")


def base_form(form: str | None) -> str:
    """``10-K/A`` -> ``10-K``."""
    return (form or "").strip().upper().removesuffix("/A")


def apply_amendments[T](
    records: Iterable[T],
    *,
    key: Callable[[T], Hashable],
    accession: Callable[[T], str],
    form: Callable[[T], str],
    filed: Callable[[T], date | None],
) -> tuple[list[T], int]:
    """Drop the records that a later amendment restates.

    ``key`` names the content a record states (an owner's transaction on a day,
    a proxy year, a fund's report month). Where amendments exist for a key, the
    latest amendment's records stand for it, along with anything filed after it;
    everything else about that key is replaced. Keys no amendment mentions are
    untouched, so two equal entries in one filing both stay.

    Returns the surviving records in their given order and how many were dropped.
    """
    items = list(records)
    latest: dict[Hashable, tuple[date, str]] = {}
    for item in items:
        if is_amendment(form(item)):
            order = (filed(item) or date.min, accession(item))
            name = key(item)
            if name not in latest or order > latest[name]:
                latest[name] = order

    def survives(item: T) -> bool:
        winner = latest.get(key(item))
        if winner is None:
            return True
        day, number = winner
        if accession(item) == number:
            return True
        return not is_amendment(form(item)) and (filed(item) or date.min) > day

    kept = [item for item in items if survives(item)]
    return kept, len(items) - len(kept)
