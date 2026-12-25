"""Statement lines laid out by period: cell by cell, with where each came from."""

from __future__ import annotations

from collections.abc import Callable, Iterable, Mapping
from dataclasses import dataclass, field, replace
from datetime import date, timedelta
from typing import Any

from rustbar_edgar.clean import facts as factual, periods as period_math
from rustbar_edgar.clean.calendar import FiscalCalendar
from rustbar_edgar.clean.periods import Amount, QuarterKey
from rustbar_edgar.methods._facts_data import CompanyData
from rustbar_edgar.methods._lines import INCOME, Line, full

_DAY = timedelta(days=1)

type Solve = Callable[[list[Amount], FiscalCalendar], dict[QuarterKey, Amount]]


@dataclass(frozen=True)
class Cell:
    """One line for one period."""

    value: int | float | None
    start: date | None
    end: date
    accessions: tuple[str, ...] = ()
    flags: tuple[str, ...] = ()
    concept: str = ""
    #: For a restated figure, what the first filing said and which one it was.
    original: tuple[int | float, str] | None = None


@dataclass
class Row:
    key: str
    start: date | None
    end: date
    cells: dict[str, Cell]
    #: Why a line has no figure: a reason and the lines it would need.
    gaps: dict[str, tuple[str, tuple[str, ...]]] = field(default_factory=dict)


def unit_of(data: CompanyData, line: Line) -> str:
    if line.type == "shares":
        return "shares"
    return f"{data.currency} per share" if line.type == "per_share" else data.currency


def merged(data: CompanyData, line: Line, first: bool = False) -> dict[tuple, Cell]:
    """One value per period from all of the line's concepts.

    ``first`` takes what was first reported instead of the latest figure.
    """
    unit = unit_of(data, line)
    concepts = data.sheet if line.kind == "instant" else data.concepts
    found: dict[tuple, list[tuple[int, int, str, factual.Resolved]]] = {}
    for tier, tags in enumerate(line.tiers):
        for order, concept in enumerate(full(tag) for tag in tags):
            for period, item in concepts.get(concept, {}).get(unit, {}).items():
                if isinstance(item.value, (int, float)):
                    found.setdefault(period, []).append((tier, order, concept, item))
    out: dict[tuple, Cell] = {}
    for (start, end), candidates in found.items():
        best_tier = min(c[0] for c in candidates)
        tier = [c for c in candidates if c[0] == best_tier]
        latest = max(tier, key=lambda c: (c[3].fact.filed or date.min, -c[1]))
        earliest = min(tier, key=lambda c: (c[3].first.filed or date.min, c[1]))
        _, _, concept, item = latest
        original = earliest[3].first
        chosen = original if first else item.fact
        flags = tuple(f for f in chosen.flags)
        before = None
        if not first and not factual.same_number(original, item.fact):
            flags = (*flags, "restated")
            before = (original.value, original.accession)
        out[(start, end)] = Cell(
            chosen.value,  # type: ignore[arg-type]
            start,
            end,
            (chosen.accession,) if chosen.accession else (),
            flags,
            earliest[2] if first else concept,
            before,  # type: ignore[arg-type]
        )
    if line.kind == "flow":
        for period in mislabelled_quarters(out):
            del out[period]
    return out


def mislabelled_quarters(series: Mapping[tuple, Cell]) -> list[tuple]:
    """Quarters that state the whole year's figure.

    Oracle's annual reports give the year's revenue the dates of the fourth
    quarter as well. A quarter can equal its year only if the rest of it is
    zero, so one that does beside other figures of that year is left out.
    """
    spans = [(s, e, c.value) for (s, e), c in series.items() if s is not None and c.value]
    years = {(e, v): s for s, e, v in spans if (e - s).days > 340}
    wrong = []
    for start, end, value in spans:
        first = years.get((end, value))
        if first is None or (end - start).days > 100:
            continue
        if any(first <= s and e <= start and v != value for s, e, v in spans):
            wrong.append((start, end))
    return wrong


def _as_filed(cells: dict[str, Cell], series: Mapping[tuple, Cell]) -> dict[str, Cell]:
    """The cells a filing states outright, with their concept and first figure back."""
    out = {}
    for key, cell in cells.items():
        filed = series.get((cell.start, cell.end))
        same = filed and filed.value == cell.value and filed.accessions == cell.accessions
        out[key] = replace(cell, concept=filed.concept, original=filed.original) if same else cell
    return out


# --- which periods exist ----------------------------------------------------


def _newest(current: Cell | None, cell: Cell) -> Cell:
    return cell if current is None or cell.end >= current.end else current


def annual_cells(data: CompanyData, series: Mapping[tuple, Cell],
                 kinds: tuple[str, ...] = ("annual", "transition")) -> dict[str, Cell]:
    """Cells by fiscal year; with ``kinds=("half",)``, by its first half."""
    out: dict[str, Cell] = {}
    for (start, end), cell in series.items():
        if start is None:
            continue
        period = data.calendar.label(start, end)
        if period.kind in kinds:
            key = f"{period.year.key}H1" if period.kind == "half" else period.key
            out[key] = _newest(out.get(key), cell)
    return out


def period_ends(data: CompanyData, annual: bool, half: bool = False) -> dict[str, tuple[date | None, date]]:
    """``key -> (start, end)`` of every fiscal year or quarter any fact reports."""
    ends: dict[str, tuple[date | None, date]] = {}
    seen = {
        period
        for units in data.concepts.values()
        for by_period in units.values()
        for period in by_period
        if period[0] is not None
    }
    for start, end in sorted(seen, key=lambda p: (p[1], p[0])):
        period = data.calendar.label(start, end)
        if half:
            if period.kind == "half":
                ends[f"{period.year.key}H1"] = (start, end)
        elif annual:
            if period.kind in ("annual", "transition"):
                ends[period.key] = (start, end)
        elif period.kind == "quarter":
            ends[f"{period.year.key}Q{period.quarter}"] = (start, end)
        elif period.kind in ("annual", "half", "nine_months"):
            # The last quarter of a year-to-date amount.
            key = f"{period.year.key}Q{period.quarter}"
            ends.setdefault(key, (None, end))
    return ends


def instant_near(series: Mapping[tuple, Cell], day: date, slack: int = 6) -> Cell | None:
    for distance in range(slack + 1):
        for moment in (day - distance * _DAY, day + distance * _DAY):
            cell = series.get((None, moment))
            if cell:
                return cell
    return None


# --- quarters ----------------------------------------------------------------


def _amounts(series: Mapping[tuple, Cell]) -> list[Amount]:
    return [
        Amount(cell.value, end, start, cell.accessions, cell.flags)
        for (start, end), cell in series.items()
        if start is not None
    ]


def _cells(quarters: Mapping[QuarterKey, Amount], data: CompanyData) -> dict[str, Cell]:
    out: dict[str, Cell] = {}
    for amount in sorted(quarters.values(), key=lambda a: a.end):
        assert amount.start is not None
        period = data.calendar.label(amount.start, amount.end)
        out[f"{period.year.key}Q{period.quarter}"] = Cell(
            amount.value, amount.start, amount.end, amount.sources, amount.flags
        )
    return out


class Quarters:
    """Quarterly values of each line, as ``periods.QuarterKey`` amounts."""

    def __init__(self, data: CompanyData, lines: Iterable[Line], first: bool = False) -> None:
        self.data = data
        self.first = first
        self.series = {line.key: merged(data, line, first) for line in lines}
        self.amounts: dict[str, dict[QuarterKey, Amount]] = {}
        calendar = data.calendar
        flows = [line for line in lines if line.kind in ("flow", "average")]
        for line in flows:
            solve = period_math.flow_quarters if line.kind == "flow" else period_math.average_quarters
            self.amounts[line.key] = self._by_tier(line, solve)
        for line in (x for x in lines if x.kind == "per_share"):
            # EPS can be recomputed from its parts; dividends per share cannot.
            earnings, shares = self.parts(line) if line.key.startswith("eps") else ({}, {})
            self.amounts[line.key] = period_math.per_share(
                _amounts(self.series[line.key]), calendar, earnings, shares
            )

    def _by_tier(self, line: Line, solve: Solve) -> dict[QuarterKey, Amount]:
        """Quarters worked out inside one tier at a time; lower tiers only fill gaps.

        Subtracting across tiers would take one definition from another (net
        income with and without noncontrolling interests, say). A lower tier
        that gives this filer the same figures wherever both are reported is
        the same definition, and is read together with the tier above.
        """
        groups: list[tuple[str, ...]] = []
        for tier in line.tiers:
            if groups and self._agree(line, groups[0], tier):
                groups[0] = (*groups[0], *tier)
            else:
                groups.append(tier)
        found: dict[QuarterKey, Amount] = {}
        for tags in groups:
            series = merged(self.data, replace(line, tiers=(tags,)), self.first)
            for key, amount in solve(_amounts(series), self.data.calendar).items():
                found.setdefault(key, amount)
        return found

    def _agree(self, line: Line, upper: tuple[str, ...], lower: tuple[str, ...]) -> bool:
        above = merged(self.data, replace(line, tiers=(upper,)), self.first)
        below = merged(self.data, replace(line, tiers=(lower,)), self.first)
        both = above.keys() & below.keys()
        return bool(both) and all(above[p].value == below[p].value for p in both)

    def parts(self, line: Line) -> tuple[dict[QuarterKey, Amount], dict[QuarterKey, Amount]]:
        """The earnings and share quarters an EPS line is made of."""
        lines = {x.key: x for x in INCOME}
        shares_key = "shares_basic" if line.key == "eps_basic" else "shares_diluted"
        earnings: dict[QuarterKey, Amount] = {}
        for key in ("net_income", "net_income_common"):
            earnings.update(self._by_tier(lines[key], period_math.flow_quarters))
        shares = period_math.average_quarters(
            _amounts(merged(self.data, lines[shares_key], self.first)), self.data.calendar
        )
        if line.key == "eps_diluted" and self._undiluted(lines):
            # A filer with nothing dilutive tags one share count for both.
            basic = merged(self.data, lines["shares_basic"], self.first)
            shares = {**period_math.average_quarters(_amounts(basic), self.data.calendar), **shares}
        return earnings, shares

    def _undiluted(self, lines: Mapping[str, Line]) -> bool:
        """Whether the latest reported basic and diluted EPS are the same figure."""
        basic = merged(self.data, lines["eps_basic"], self.first)
        diluted = merged(self.data, lines["eps_diluted"], self.first)
        both = max(basic.keys() & diluted.keys(), key=lambda p: p[1], default=None)
        return both is not None and basic[both].value == diluted[both].value

    def cells(self, key: str) -> dict[str, Cell]:
        return _cells(self.amounts.get(key, {}), self.data)


def trailing(quarters: Quarters, line: Line) -> dict[str, Cell]:
    """Trailing twelve months at each quarter end."""
    data = quarters.data
    mine = quarters.amounts.get(line.key, {})
    out: dict[QuarterKey, Amount] = {}
    if line.kind == "per_share":
        if line.key.startswith("eps"):
            earnings, shares = quarters.parts(line)
            for key in earnings:
                amount = period_math.ttm_per_share(earnings, shares, key)
                if amount:
                    out[key] = amount
    else:
        fold = period_math.ttm_average if line.kind == "average" else period_math.ttm
        for key in mine:
            amount = fold(mine, key)
            if amount:
                out[key] = amount
    return _cells_of_window(out, data)


def _cells_of_window(amounts: Mapping[QuarterKey, Amount], data: CompanyData) -> dict[str, Cell]:
    out: dict[str, Cell] = {}
    for (year, quarter), amount in amounts.items():
        period = data.calendar.year_for(amount.end)
        out[f"{period.key}Q{quarter}"] = Cell(
            amount.value, amount.start, amount.end, amount.sources, amount.flags
        )
    return out


# --- rows --------------------------------------------------------------------


def lay_out(data: CompanyData, lines: tuple[Line, ...], period: str, first: bool = False) -> list[Row]:
    """Every period's row, newest first, unfiltered."""
    annual, half = period == "annual", period == "half"
    spans = period_ends(data, annual, half)
    quarters = None if annual or half else Quarters(data, lines, first)
    columns: dict[str, dict[str, Cell]] = {}
    series = {}
    for line in lines:
        series[line.key] = quarters.series[line.key] if quarters else merged(data, line, first)
    # A balance sheet has no trailing figure: its quarter ends stand.
    ttm = period == "ttm" and any(line.kind != "instant" for line in lines)
    for line in lines:
        if line.kind in ("instant", "begin", "end"):
            continue
        if annual:
            columns[line.key] = annual_cells(data, series[line.key])
        elif half:
            columns[line.key] = annual_cells(data, series[line.key], ("half",))
        elif ttm:
            assert quarters
            columns[line.key] = _as_filed(trailing(quarters, line), series[line.key])
        else:
            assert quarters
            columns[line.key] = _as_filed(quarters.cells(line.key), series[line.key])

    rows: list[Row] = []
    for key, (start, end) in spans.items():
        cells = {k: column[key] for k, column in columns.items() if key in column}
        starts = [c.start for c in cells.values() if c.start]
        start = min(starts) if starts else start
        if ttm and not starts:
            start = end - timedelta(days=364)
        elif start is None:
            previous = [e for _, e in spans.values() if e < end]
            start = max(previous) + _DAY if previous else None
        for line in lines:
            if line.kind in ("instant", "end"):
                cell = instant_near(series[line.key], end, 3)
            elif line.kind == "begin" and start:
                cell = instant_near(series[line.key], start - _DAY)
            else:
                continue
            if cell:
                cells[line.key] = cell
        if start:
            _cash_pair(data, lines, cells, start, end, first)
        if cells:
            rows.append(Row(key, start, end, cells))
    rows.sort(key=lambda r: r.end, reverse=True)
    return rows


def _cash_pair(
    data: CompanyData,
    lines: tuple[Line, ...],
    cells: dict[str, Cell],
    start: date,
    end: date,
    first: bool,
) -> None:
    """Cash at both ends of a period from one concept, the one the net change rolls.

    Filers differ in whether restricted cash and discontinued operations are in.
    """
    line = next((x for x in lines if x.key == "cash_end"), None)
    if line is None:
        return
    change = cells.get("net_change_in_cash")
    pairs: list[tuple[Cell, Cell]] = []
    for concept in line.concepts:
        series = merged(data, replace(line, tiers=((concept.partition(":")[2],),)) if
                        concept.startswith("us-gaap:") else
                        replace(line, tiers=((f"ifrs:{concept.partition(':')[2]}",),)), first)
        finish = instant_near(series, end, 3)
        begin = instant_near(series, start - _DAY)
        if finish and begin:
            pairs.append((begin, finish))
    for begin, finish in pairs:
        if change and abs(finish.value - begin.value - change.value) <= abs(change.value) * 1e-6 + 1e6:  # type: ignore[operator]
            break
    else:
        if not pairs:
            return
        begin, finish = pairs[0]
    cells["cash_beginning"], cells["cash_end"] = begin, finish


def derive(cell_values: Mapping[str, Cell], terms: tuple[tuple[str, int], ...],
           optional: tuple[str, ...] = ()) -> Cell | None:
    """A line computed from others, flagged ``derived``; None when a needed one is missing."""
    used: list[tuple[int, Cell]] = []
    for key, sign in terms:
        cell = cell_values.get(key)
        if cell is None or cell.value is None:
            if key in optional:
                continue
            return None
        used.append((sign, cell))
    if not used:
        return None
    value: Any = round(sum(sign * cell.value for sign, cell in used), 4)  # type: ignore[operator]
    if float(value).is_integer():
        value = int(value)
    head = used[0][1]
    return replace(
        head,
        value=value,
        accessions=tuple(dict.fromkeys(a for _, c in used for a in c.accessions)),
        flags=tuple(dict.fromkeys([f for _, c in used for f in c.flags] + ["derived"])),
        concept="",
        original=None,
    )
