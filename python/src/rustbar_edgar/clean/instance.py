"""A filing's figures straight from its XML, by the standard library alone.

The second reading that ``verify`` holds the first against: nothing here may
come from edgartools or from SEC's companyfacts, or a fault of theirs would
agree with itself.
"""

from __future__ import annotations

import io
import re
import xml.etree.ElementTree as ET
from collections.abc import Iterable
from datetime import date, timedelta
from typing import NamedTuple

_XBRLI = "{http://www.xbrl.org/2003/instance}"
_NIL = "{http://www.w3.org/2001/XMLSchema-instance}nil"


class Figure(NamedTuple):
    #: Without its prefix: ``Revenues``.
    name: str
    start: str | None
    end: str
    value: float


def instance_name(documents: Iterable[str]) -> str | None:
    """Which of a filing's documents has the figures: the one drawn from the
    inline report, or an older filing's own."""
    names = list(documents)
    return next((n for n in names if n.endswith("_htm.xml")), None) or next(
        (n for n in names if re.search(r"\d{8}\.xml$", n)), None)


def figures(xml: bytes) -> list[Figure]:
    """Every number of the whole company; those of its parts are left out."""
    if b"<!ENTITY" in xml[:4096]:
        raise ValueError("an instance has no entities")
    root = ET.parse(io.BytesIO(xml)).getroot()
    periods: dict[str | None, tuple[str | None, str]] = {}
    for context in root.iter(_XBRLI + "context"):
        if context.find(f".//{_XBRLI}segment") is not None or context.find(f".//{_XBRLI}scenario") is not None:
            continue
        said = {tag: (context.findtext(f"{_XBRLI}period/{_XBRLI}{tag}") or "").strip()[:10]
                for tag in ("startDate", "endDate", "instant")}
        if end := said["endDate"] or said["instant"]:
            periods[context.get("id")] = (said["startDate"] or None, end)
    out = []
    for item in root:
        period = periods.get(item.get("contextRef"))
        if period is None or not item.get("unitRef") or item.get(_NIL) == "true":
            continue
        try:
            value = float((item.text or "").strip())
        except ValueError:
            continue
        out.append(Figure(str(item.tag).rpartition("}")[2], *period, value))
    return out


class Filed:
    """The figures of one filing, by name and period."""

    def __init__(self, found: Iterable[Figure]) -> None:
        self._values: dict[tuple[str, str | None, str], list[float]] = {}
        for name, start, end, value in found:
            self._values.setdefault((name, start, end), []).append(value)

    def of(self, concept: str, start: date | None, end: date, opening: bool = False) -> list[float]:
        """What the filing says of ``concept`` for a period, or on its last day;
        ``opening``: on the day before it began."""
        name = concept.rpartition(":")[2]
        if opening:
            return self._values.get((name, None, str(start - timedelta(days=1))), []) if start else []
        during = self._values.get((name, str(start), str(end)), []) if start else []
        return during or self._values.get((name, None, str(end)), [])

    def amounts(self, start: date | None, end: date) -> list[float]:
        """Every figure of a period, whatever its name."""
        period = (str(start) if start else None, str(end))
        return [v for (_, *when), values in self._values.items() if tuple(when) == period for v in values]


def same(shown: float, filed: float) -> bool:
    """Alike but for the sign, which a statement turns for reading, and for the
    digits a later report rounds away: 611,765,815 shares are its 611,766,000."""
    shown, filed = abs(shown), abs(filed)
    apart = abs(shown - filed)
    if apart <= max(filed, 1.0) * 1e-9:
        return True
    unit = 1
    while filed >= 1000 * unit and filed % (unit * 10) == 0:
        unit *= 10
    return unit > 1 and filed >= 100 * unit and apart <= unit / 2
