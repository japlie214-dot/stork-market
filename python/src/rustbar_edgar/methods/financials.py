"""Statements, ratios, latest figures and point-in-time series from companyfacts."""

from __future__ import annotations

import re
from collections.abc import Mapping
from dataclasses import dataclass, replace
from datetime import date, timedelta

from rustbar_edgar import cache
from rustbar_edgar.clean import checks as checking, periods as period_math
from rustbar_edgar.context import Context
from rustbar_edgar.dataset import Column, Dataset, cursor_offset
from rustbar_edgar.errors import bad_request, no_data
from rustbar_edgar.methods import _periods_table as layout
from rustbar_edgar.methods._facts_data import CompanyData, load
from rustbar_edgar.methods._lines import BALANCE, CASH_FLOW, INCOME, STATEMENTS, Line
from rustbar_edgar.methods._periods_table import Cell, Row, annual_cells, derive, merged
from rustbar_edgar.registry import Param, method

PERIODS = ("annual", "quarterly", "ttm")
VIEWS = ("standard", "as_reported", "as_first_reported")
_COMPANY = Param("company", "company", required=True, description="ticker, CIK or name")

_EDGAR_STATEMENT = {
    "income": "IncomeStatement",
    "balance": "BalanceSheet",
    "cash_flow": "CashFlowStatement",
    "equity": "StatementOfEquity",
    "comprehensive": "ComprehensiveIncome",
}
#: A period's row is shown when it has at least one of these.
_ANCHORS = {
    "income": ("revenue", "net_income"),
    "balance": ("total_assets",),
    "cash_flow": ("operating_cash_flow",),
    "equity": ("ending_equity", "beginning_equity"),
    "comprehensive": ("comprehensive_income", "net_income", "other_comprehensive_income"),
}
#: Lines whose quarters are checked against the year.
_ADDS_UP = ("revenue", "gross_profit", "operating_income", "net_income",
            "operating_cash_flow", "capital_expenditures")
#: Read only to build another line.
_HIDDEN = ("temporary_equity_parent", "redeemable_nci", "debt_reported_total", "debt_combined",
           "commercial_paper", "other_short_term_borrowings", "bonds_noncurrent", "bonds_current",
           "borrowings_noncurrent")
_TOTAL_DEBT = ("Borrowings, short-term and long-term with the current part. Leases are in only "
               "where the filer's own debt figure has them. A bank's deposits and repurchase "
               "agreements are not counted, nor borrowings the filer shows on lines of "
               "their own beside these.")
#: Names of balances that are money borrowed, and of those that only sound like it.
_BORROWING = re.compile(
    r"Borrowings|DebtAndCapitalLease|LongTermDebt|LongtermDebt|ShortTermDebt|SecuredDebt|UnsecuredDebt|"
    r"SubordinatedDebt|ConvertibleDebt|DebtCurrent|NotesPayable|NotesAndLoans|LoansPayable|SeniorNotes|"
    r"CommercialPaper|LinesOfCredit|LineOfCredit|Debentures|SubordinatedLiabilities|BondsIssued|DebtInstrumentCarryingAmount")
_NOT_BORROWING = re.compile(
    r"Securities|FairValue|Unamortized|IssuanceCost|Discount|Premium|Rate|Capacity|Receivable|"
    r"Investment|Available|Deferred|HeldToMaturity|Unused")
_DEPOSITS = ("Deposits", "DepositsFromBanks", "DepositsFromCustomers")
#: Cash borrowed or paid back: the company borrows, whatever the balances say.
_BORROWED = re.compile(r"(Proceeds|Repayments?).*(Debt|Borrowings|NotesPayable|LinesOfCredit|Bonds)")
_EXTRA_COLUMNS = {
    "balance": [("total_debt", "Total debt", "long_term_debt")],
    "cash_flow": [("free_cash_flow", "Free cash flow", "operating_cash_flow")],
}


# --- derived lines -----------------------------------------------------------


def _fill(row: Row, key: str, terms: tuple, optional: tuple = ()) -> None:
    cells = row.cells
    if key not in cells:
        found = derive(cells, terms, optional)
        if found:
            cells[key] = found
        else:
            needs = tuple(k for k, _ in terms if k not in cells and k not in optional)
            row.gaps[key] = ("needs_parts", needs)


def _newest_filing(data: CompanyData, cell: Cell) -> date:
    return max((data.filings[a][1] or date.min for a in cell.accessions if a in data.filings),
               default=date.min)


def _off(total: Cell, *parts: Cell | None) -> float:
    return abs(total.value - sum(p.value for p in parts if p))  # type: ignore[operator, misc]


def _one_vintage(data: CompanyData, cells: dict[str, Cell]) -> None:
    """Drop totals and parts that a later presentation of the date left behind."""
    assets, both = cells.get("total_assets"), cells.get("total_liabilities_and_equity")
    if (assets and both and assets.value != both.value
            and _newest_filing(data, assets) > _newest_filing(data, both)):
        del cells["total_liabilities_and_equity"]
        both = None
    total = both or assets
    debts, equity = cells.get("total_liabilities"), cells.get("total_equity")
    mezzanine = [cells[k] for k in ("temporary_equity", "temporary_equity_parent",
                                    "redeemable_nci") if k in cells]
    # Already inside liabilities or equity: adding it again would count it twice.
    if total and debts and equity and mezzanine and not _off(total, debts, equity):
        for key in ("temporary_equity", "temporary_equity_parent", "redeemable_nci"):
            cells.pop(key, None)


def _derive(data: CompanyData, statement: str, row: Row) -> None:
    cells = row.cells
    if statement == "income":
        _insurer(row)
        # An insurer's cost of revenue is that of the goods it sells beside its policies.
        if not any(c.startswith("us-gaap:PolicyholderBenefitsAndClaimsIncurred") for c in data.concepts):
            _fill(row, "gross_profit", (("revenue", 1), ("cost_of_revenue", -1)))
    elif statement == "cash_flow":
        _fill(row, "free_cash_flow",
              (("operating_cash_flow", 1), ("capital_expenditures", -1)))
    elif statement == "balance":
        _fill(row, "total_equity", (("stockholders_equity", 1), ("minority_interest", 1)),
              ("minority_interest",))
        before = set(cells)
        _one_vintage(data, cells)
        row.gaps.update({k: ("superseded", ()) for k in before - cells.keys()})
        _fill(row, "temporary_equity",
              (("temporary_equity_parent", 1), ("redeemable_nci", 1)),
              ("temporary_equity_parent", "redeemable_nci"))
        _fill(row, "total_liabilities",
              (("total_liabilities_and_equity", 1), ("total_equity", -1), ("temporary_equity", -1)),
              ("temporary_equity",))
        _total_debt(data, row)


_BENEFITS = "us-gaap:BenefitsLossesAndExpenses"


def _insurer(row: Row) -> None:
    """MetLife tags its adjusted earnings, a figure of a note, as operating income."""
    cells = row.cells
    revenue, costs, shown = (cells.get(k) for k in ("revenue", "costs_and_expenses", "operating_income"))
    if (revenue and costs and shown and costs.concept == _BENEFITS
            and abs(revenue.value - costs.value - shown.value) > 0.01 * abs(revenue.value)):  # type: ignore[operator]
        del cells["operating_income"]
        row.gaps["operating_income"] = ("never_tagged", ())


def _total_debt(data: CompanyData, row: Row) -> None:
    """Total debt from whichever way the filer splits it; never counted twice."""
    cells = row.cells
    short, paper = cells.get("short_term_borrowings"), cells.get("commercial_paper")
    # Commercial paper is all of the short-term borrowings only where no other is told.
    if short and paper and short.concept == paper.concept and "other_short_term_borrowings" in cells:
        cells["short_term_borrowings"] = derive(  # type: ignore[assignment]
            cells, (("commercial_paper", 1), ("other_short_term_borrowings", 1)))
        short = cells["short_term_borrowings"]
    current = cells.get("current_long_term_debt")
    # One figure under two names (a year's loans all falling due) is one debt.
    if short and current and short.concept.startswith("ifrs") and short.value == current.value:
        short = None
    reported = cells.get("debt_reported_total")
    ifrs = reported is not None and reported.concept == "ifrs-full:Borrowings"
    terms: tuple = ()
    if ifrs:
        terms = (("debt_reported_total", 1),)
        long = cells.get("borrowings_noncurrent")
        # Sony's "Borrowings" is its long-term debt: the short-term loans stand beside it.
        if (short and long and current and short.value > current.value  # type: ignore[operator]
                and abs(reported.value - long.value - current.value) <= abs(reported.value) * 1e-4):  # type: ignore[operator, union-attr]
            terms += (("short_term_borrowings", 1),)
    elif "long_term_debt" in cells:
        terms = (("long_term_debt", 1),)
        terms += (("current_long_term_debt", 1),) if current else ()
        terms += (("short_term_borrowings", 1),) if short else ()
    elif reported:
        terms = (("debt_reported_total", 1),)
        terms += (("short_term_borrowings", 1),) if short else ()
    elif "debt_combined" in cells:
        terms = (("debt_combined", 1),)
    elif "bonds_noncurrent" in cells:
        bonds, loans = cells["bonds_noncurrent"], cells.get("borrowings_noncurrent")
        due = cells.get("bonds_current")
        # Loans larger than the bonds, or a current part smaller than them,
        # may already hold the bonds: then neither can be added.
        if (not loans or loans.value < bonds.value) and (  # type: ignore[operator]
                not current or not due or current.value >= due.value):  # type: ignore[operator]
            terms = (("bonds_noncurrent", 1),)
            terms += (("borrowings_noncurrent", 1),) if loans else ()
            terms += ((("current_long_term_debt", 1),) if current
                      else (("bonds_current", 1),) if due else ())
            terms += (("short_term_borrowings", 1),) if short else ()
    # "Other" short-term borrowings with nothing beside them are a part, not the whole.
    if not ifrs and short is None and "other_short_term_borrowings" in cells:
        terms = ()
    if terms:
        _fill(row, "total_debt", terms)
    else:
        row.gaps["total_debt"] = (
            "debt_incomplete" if _borrows(data, row) else "no_borrowings_listed", ())


def _borrows(data: CompanyData, row: Row) -> bool:
    """Whether anything of the year to this date says the company owes borrowed money."""
    since = row.end - timedelta(days=360)  # short of the year end before
    for concept, units in data.concepts.items():
        name = concept.partition(":")[2]
        borrowed = "DebtMaturitiesRepayments" in name or _BORROWED.search(name) or (
            _BORROWING.search(name) and not _NOT_BORROWING.search(name))
        # A bank borrows, whichever of its debts it tagged.
        if not (borrowed and "Securities" not in name or name in _DEPOSITS):
            continue
        if any(item.value and since < end <= row.end
               for by_period in units.values() for (_, end), item in by_period.items()):
            return True
    return False


#: Amounts that cannot be below zero.
_NEVER_NEGATIVE = ("revenue", "cost_of_revenue", "capital_expenditures", "acquisitions",
                   "dividends_paid", "share_buybacks", "debt_issued", "debt_repaid")


def _drop_impossible(row: Row) -> None:
    """A negative difference means the year and its quarters are on different bases."""
    for key in _NEVER_NEGATIVE:
        cell = row.cells.get(key)
        if cell and "derived" in cell.flags and cell.value is not None and cell.value < 0:
            del row.cells[key]
            row.gaps[key] = ("bases_differ", ())


def statement_rows(data: CompanyData, statement: str, period: str, first: bool = False) -> list[Row]:
    """The standard lines of one statement by period, newest first."""
    rows = _plain_rows(data, statement, period, first)
    if period in ("quarterly", "ttm") and not first and statement in ("income", "cash_flow"):
        _mark_suspects(data, statement, period, rows)
    return rows


def _plain_rows(data: CompanyData, statement: str, period: str, first: bool = False) -> list[Row]:
    lines = STATEMENTS[statement][2]
    rows = layout.lay_out(data, lines, period, first)
    for row in rows:
        _drop_impossible(row)
        _derive(data, statement, row)
    anchors = _ANCHORS[statement]
    return [row for row in rows if any(k in row.cells for k in anchors)]


def _require(rows: list[Row], data: CompanyData, period: str) -> None:
    if rows:
        return
    name = data.entity["name"]
    if period != "annual" and layout.period_ends(data, True):
        foreign = any(form.startswith(("20-F", "40-F")) for form, _, _ in data.filings.values())
        why = ("its interim reports (6-K) carry no quarterly XBRL there" if foreign
               else "its filings tagged none")
        raise no_data(f"SEC's data has no quarterly figures for {name}: {why}. "
                      "Ask for period=annual.")
    raise no_data(f"SEC has no XBRL figures of this kind for {name}")


# --- tables ------------------------------------------------------------------


def _row_key(row: Row, period: str) -> str:
    return f"TTM {row.key}" if period == "ttm" else row.key


_LINES = {line.key: line for _, _, lines in STATEMENTS.values() for line in lines}


def _why_blank(data: CompanyData, row: Row, key: str, period: str) -> dict:
    """Why a period has no figure for a line: only what the data shows."""
    reason, needs = row.gaps.get(key, ("", ()))
    line = _LINES.get(key)
    if not reason:
        concepts = [data.concepts.get(c) for c in line.concepts] if line else []
        periods = {p for units in concepts if units for by_period in units.values()
                   for p in by_period}
        if key in data.unstated:
            reason = "not_on_statement"
        elif not periods:
            reason = "never_tagged"
        elif period != "annual" and line.kind not in ("instant", "begin", "end") and any(
            start and start <= row.end <= end and (end - start).days > 300
            for start, end in periods
        ):
            reason = "only_yearly"
        else:
            reason = "not_this_period"
    return {"why": reason, "needs": list(needs)} if needs else {"why": reason}


def _told(table: Dataset, data: CompanyData, row: Row, keys: list[str], period: str) -> dict:
    """Of each figure, the filings it is from; of each blank, the reason."""
    usual = {c.key: c.concept for c in table.columns}
    out: dict[str, dict] = {}
    for key in keys:
        cell = row.cells.get(key)
        if cell is None or cell.value is None:
            out[key] = _why_blank(data, row, key, period)
            continue
        told: dict = {"src": [i for a in cell.accessions
                              if (i := data.source(table, a)) is not None]}
        if cell.concept and cell.concept != usual.get(key):
            told["concept"] = cell.concept
        if cell.original:
            told["first"] = cell.original[0]
            told["first_src"] = data.source(table, cell.original[1])
        out[key] = told
    return out


def _emit(
    table: Dataset, data: CompanyData, rows: list[Row], period: str, keys: list[str],
) -> None:
    """Add ``rows`` to a table whose first three columns are the period."""
    derived = split = restated = suspect = 0
    for row in rows:
        values = {"period": _row_key(row, period), "period_start": row.start,
                  "period_end": row.end}
        flags = {}
        accessions: dict[str, None] = {}
        for key in keys:
            cell = row.cells.get(key)
            if cell is None:
                continue
            values[key] = cell.value
            accessions.update(dict.fromkeys(cell.accessions))
            if cell.flags:
                flags[key] = cell.flags
                derived += "derived" in cell.flags
                split += "split_adjusted" in cell.flags
                restated += "restated" in cell.flags
                suspect += "suspect" in cell.flags
        src = [i for a in accessions if (i := data.source(table, a)) is not None]
        table.add_row(values["period"], values, src=src, flags=flags,
                      cells=_told(table, data, row, keys, period))
    if data.lag:
        table.warn(data.lag)
    if data.read:
        table.cleaned("read_from_filing", len(data.read), "SEC's data feed lacks them, so their "
                      f"figures come from the filings themselves: {', '.join(data.read)}")
    table.cleaned("dedupe", data.collapsed, "repeated facts of the company collapsed to one")
    table.cleaned("restated", restated, "cells a later filing changed")
    table.cleaned("derived", derived, "cells computed from reported figures")
    table.cleaned("split_adjusted", split, "cells on today's share basis")
    table.cleaned("suspect", suspect, "cells that look wrong as filed, shown unchanged")


def _period_columns() -> list[Column]:
    return [
        Column("period", "Period"),
        Column("period_start", "Start", "date"),
        Column("period_end", "End", "date"),
    ]


def _line_column(data: CompanyData, line: Line, rows: list[Row]) -> Column:
    used = dict.fromkeys(r.cells[line.key].concept for r in rows if line.key in r.cells)
    used.pop("", None)
    concept = next(iter(used), None)
    return Column(
        line.key,
        line.label,
        line.type,
        unit=layout.unit_of(data, line),
        group=line.group or None,
        description=f"Concepts: {', '.join(used)}" if len(used) > 1 else None,
        concept=concept,
        filer_label=data.labels.get(concept) if concept else None,
    )


def _page(rows: list, cursor: str | None, limit: int) -> tuple[list, str | None]:
    start = cursor_offset(cursor)
    return rows[start:start + limit], str(start + limit) if start + limit < len(rows) else None


# --- checks ------------------------------------------------------------------


def _balance_checks(table: Dataset, rows: list[Row], period: str) -> None:
    table.run_checks()
    computed = {_row_key(r, period) for r in rows
                if "derived" in getattr(r.cells.get("total_liabilities"), "flags", ())}
    if computed:
        table.checks = [c for c in table.checks
                        if not (c["row"] in computed and c["name"] == "liabilities + equity = total")]
        table.warn("Where total liabilities are not reported they are computed from the total.")


def _cash_checks(table: Dataset, rows: list[Row], period: str) -> None:
    table.run_checks()
    for row in rows:
        cells = row.cells
        parts = [(1, cells.get(k)) for k in
                 ("operating_cash_flow", "investing_cash_flow", "financing_cash_flow")]
        total = cells.get("net_change_in_cash")
        if total is None or any(c is None for _, c in parts):
            continue
        effect = cells.get("fx_effect")
        signed = [(1, c.value) for _, c in parts] + [(1, effect.value if effect else 0)]
        table.check(checking.identity(
            "change in cash = operating + investing + financing + exchange",
            _row_key(row, period), total.value, signed))


@dataclass(frozen=True)
class _YearCheck:
    """One line's four quarters against its fiscal year."""

    year: str
    line: str
    result: dict
    #: The year was restated after its quarters; the derived Q4 takes it all.
    stale: bool

    @property
    def suspects(self) -> list[str]:
        names = [f"{self.year}Q{n}" for n in (1, 2, 3, 4)]
        if not self.result["ok"]:
            return names
        return names[3:] if self.stale else []


def _year_checks(data: CompanyData, statement: str) -> list[_YearCheck]:
    years = {r.key: r for r in _plain_rows(data, statement, "annual")}
    firsts = {r.key: r for r in _plain_rows(data, statement, "annual", first=True)}
    quarters = {r.key: r for r in _plain_rows(data, statement, "quarterly")}
    out = []
    for key, year in years.items():
        names = [f"{key}Q{n}" for n in (1, 2, 3, 4)]
        if not all(n in quarters for n in names):
            continue
        for line in _ADDS_UP:
            total = year.cells.get(line)
            parts = [quarters[n].cells.get(line) for n in names]
            if total is None or any(p is None for p in parts):
                continue
            result = checking.identity(
                f"quarters add to the year: {line}", names[3], total.value,
                [(1, p.value) for p in parts])
            if not result:
                continue
            original = firsts.get(key) and firsts[key].cells.get(line)
            stale = bool(
                original is not None
                and "derived" in parts[3].flags
                and abs(total.value - original.value) > 0.01 * abs(total.value)
                and not any("restated" in p.flags for p in parts[:3])
            )
            out.append(_YearCheck(key, line, result, stale))
    return out


def _mark_suspects(data: CompanyData, statement: str, period: str, rows: list[Row]) -> None:
    """Flag doubtful quarters, and every trailing figure that one of them is in."""
    doubtful = {(name, c.line) for c in _year_checks(data, statement) for name in c.suspects}
    if not doubtful:
        return
    ends = {r.key: r.end for r in _plain_rows(data, statement, "quarterly")} if period == "ttm" else {}
    for row in rows:
        names = [row.key] if period == "quarterly" else [
            key for key, end in ends.items() if 0 <= (row.end - end).days < 320
        ]
        for line, cell in list(row.cells.items()):
            if "suspect" not in cell.flags and any((n, line) in doubtful for n in names):
                row.cells[line] = replace(cell, flags=(*cell.flags, "suspect"))


def _quarter_checks(
    table: Dataset, data: CompanyData, statement: str, rows: list[Row]
) -> None:
    """The four quarters of a year must give the year; a restated year must not be mixed."""
    shown = {r.key for r in rows}
    for check in _year_checks(data, statement):
        if f"{check.year}Q4" not in shown:
            continue
        table.check(check.result)
        if check.stale:
            table.warn(f"{check.year} was restated after its quarters were filed; "
                       "the derived fourth quarter carries the whole difference.")
        if not check.result["ok"]:
            table.warn(f"{check.year}: {_why_apart(data, statement, check, rows)}")


def _why_apart(data: CompanyData, statement: str, check: Any, rows: list[Row]) -> str:
    """Why a year's quarters miss it, as far as the filings tell."""
    line = next(x for x in STATEMENTS[statement][2] if x.key == check.line)
    year = annual_cells(data, merged(data, line)).get(check.year)
    quarters = {c.concept for r in rows if r.key.startswith(f"{check.year}Q")
                and (c := r.cells.get(check.line)) and c.concept}
    if year and quarters and year.concept not in quarters:
        return (f"the quarters do not add to the year: they are filed as {', '.join(sorted(quarters))}, "
                f"the year as {year.concept}.")
    if year and year.original:
        return ("the quarters do not add to the year, which a later filing restated; "
                "the quarters are on the earlier basis.")
    return "the quarters do not add to the year; the filings do not say why."


# --- financials --------------------------------------------------------------


def _standard(
    data: CompanyData, statement: str, period: str, first: bool,
    cursor: str | None, limit: int,
) -> Dataset:
    name, title, lines = STATEMENTS[statement]
    everything = statement_rows(data, statement, period, first)
    half = False
    if not everything and period == "quarterly" and statement != "balance":
        # Half-yearly reporters: what there is of the year between annual reports.
        everything = statement_rows(data, statement, "half", first)
        half = bool(everything)
    _require(everything, data, period)
    rows, following = _page(everything, cursor, limit)
    columns = _period_columns()
    columns += [_line_column(data, line, rows) for line in lines if line.key not in _HIDDEN]
    for key, label, _ in _EXTRA_COLUMNS.get(statement, []):
        columns.append(Column(key, label, "money", unit=data.currency,
                              description=_TOTAL_DEBT if key == "total_debt" else None))
    table = Dataset(
        name, f"{data.entity['name']}: {title.lower()}, {period}", columns,
        entity=data.entity, currency=data.currency,
    )
    table.next = following
    _emit(table, data, rows, period, table.column_keys()[3:])
    if half:
        table.warn("SEC's data has no single quarters for this company: these are the first "
                   f"half-years its interim reports tag, the latest ending {rows[0].end}.")
    elif period == "quarterly" and statement != "balance":
        years = statement_rows(data, statement, "annual", first)
        if years and (years[0].end - everything[0].end).days > 200:
            table.warn(f"SEC's data has no quarterly figures after {everything[0].end}: the later "
                       "interim reports carry no XBRL there.")
    if period == "ttm" and any("suspect" in c.flags for r in rows for c in r.cells.values()):
        table.warn("Trailing figures flagged suspect include a quarter that does not fit "
                   "its restated year.")
    if statement == "balance":
        _balance_checks(table, rows, period)
        if period == "ttm":
            table.warn("A balance sheet is a point in time: these are the quarter ends.")
    elif statement == "cash_flow":
        _cash_checks(table, rows, period)
    else:
        table.run_checks()
        if any(not c["ok"] and c["name"].startswith("gross profit") for c in table.checks):
            table.warn("This company's gross profit is not revenue less cost of revenue "
                       "(its own definition, e.g. on product sales only); where it does not "
                       "report the figure it is computed that way.")
    if period == "quarterly" and not first and statement in ("income", "cash_flow"):
        _quarter_checks(table, data, statement, rows)
    table.drop_empty_columns()
    return table


def _concept_column(data: CompanyData, concept: str, unit: str) -> Column:
    taxonomy, _, local = concept.partition(":")
    lower = unit.casefold()
    kind = "shares" if lower == "shares" else "per_share" if "share" in lower else "money"
    if lower in ("number", "pure"):
        kind = "float"
    return Column(
        local if taxonomy == "us-gaap" else concept, data.labels.get(concept) or local,
        kind, unit=unit, concept=concept, filer_label=data.labels.get(concept),
    )


def _as_reported(
    data: CompanyData, statement: str, period: str, cursor: str | None, limit: int
) -> Dataset:
    """Every concept of the statement under the filer's own names, unmapped."""
    from edgar.entity.mappings_loader import get_primary_statement

    name, title, lines = STATEMENTS[statement]
    everything = statement_rows(data, statement, period)
    _require(everything, data, period)
    rows, following = _page(everything, cursor, limit)
    mapped = list(dict.fromkeys(c for line in lines for c in line.concepts))
    wanted = _EDGAR_STATEMENT[statement]
    others = sorted(
        c for c in data.concepts
        if c not in mapped and get_primary_statement(c.partition(":")[2]) == wanted
    )
    found: list[tuple[Column, dict[str, Cell]]] = []
    calendar = data.calendar
    for concept in (*mapped, *others):
        for unit in data.concepts.get(concept, {}):
            if len(unit) == 3 and unit.isupper() and unit != data.currency:
                continue  # convenience translations
            series = {
                key: Cell(item.value, key[0], key[1], (item.fact.accession,), item.flags, concept)
                for key, item in data.concepts[concept][unit].items()
                if isinstance(item.value, (int, float))
            }
            instant = {k: c for k, c in series.items() if k[0] is None}
            durations = {k: c for k, c in series.items() if k[0] is not None}
            cells: dict[str, Cell] = {}
            if instant:
                for row in rows:
                    cell = layout.instant_near(instant, row.end, 3)
                    if cell:
                        cells[row.key] = cell
            elif period == "annual":
                cells = layout.annual_cells(data, durations)
            else:
                amounts = layout._amounts(durations)
                column = _concept_column(data, concept, unit)
                solve = {"money": period_math.flow_quarters,
                         "shares": period_math.average_quarters}.get(column.type)
                quarters = (solve(amounts, calendar) if solve
                            else period_math.per_share(amounts, calendar, {}, {}))
                if period == "ttm":
                    if column.type == "money":
                        totals = {k: v for k in quarters if (v := period_math.ttm(quarters, k))}
                        cells = layout._cells_of_window(totals, data)
                else:
                    cells = layout._cells(quarters, data)
            if any(row.key in cells for row in rows):
                column = _concept_column(data, concept, unit)
                if any(c.key == column.key for c, _ in found):
                    column = Column(f"{column.key} [{unit}]", column.label, column.type, unit=unit,
                                    concept=concept, filer_label=column.filer_label)
                found.append((column, cells))
    table = Dataset(
        name, f"{data.entity['name']}: {title.lower()} as reported, {period}",
        _period_columns() + [c for c, _ in found], entity=data.entity, currency=data.currency,
    )
    table.next = following
    laid = [
        Row(row.key, row.start, row.end,
            {column.key: cells[row.key] for column, cells in found if row.key in cells})
        for row in rows
    ]
    _emit(table, data, laid, period, table.column_keys()[3:])
    return table


@method(
    "financials",
    title="Financial statements",
    params=[
        _COMPANY,
        Param("statement", default="income", choices=tuple(STATEMENTS)),
        Param("period", default="annual", choices=PERIODS),
        Param("view", default="standard", choices=VIEWS),
        Param("cursor", description="'next' from the previous page"),
        Param("limit", "int", default=12, minimum=1, maximum=200, description="periods"),
    ],
    forms=["10-K", "10-Q", "20-F", "40-F"],
    cache=cache.LIST,
)
def financials(
    ctx: Context, company: str, statement: str, period: str, view: str,
    cursor: str | None, limit: int,
) -> Dataset:
    data = load(ctx, company)
    if view == "as_reported":
        return _as_reported(data, statement, period, cursor, limit)
    return _standard(data, statement, period, view == "as_first_reported", cursor, limit)


# --- ratios ------------------------------------------------------------------

_RATIOS = (
    ("gross_margin", "Gross margin", "percent"),
    ("operating_margin", "Operating margin", "percent"),
    ("net_margin", "Net margin", "percent"),
    ("fcf_margin", "Free cash flow margin", "percent"),
    ("revenue_growth", "Revenue growth, year on year", "percent"),
    ("net_income_growth", "Net income growth, year on year", "percent"),
    ("eps_growth", "Diluted EPS growth, year on year", "percent"),
    ("return_on_equity", "Return on average equity", "percent"),
    ("return_on_assets", "Return on average assets", "percent"),
    ("effective_tax_rate", "Effective tax rate", "percent"),
    ("payout_ratio", "Dividend payout ratio", "percent"),
    ("current_ratio", "Current ratio", "ratio"),
    ("debt_to_equity", "Debt to equity", "ratio"),
    ("liabilities_to_assets", "Liabilities to assets", "ratio"),
)


#: What each ratio is made of: this period's lines, last year's flows, last
#: year's balances.
_RATIO_PARTS: dict[str, tuple[tuple[str, ...], tuple[str, ...], tuple[str, ...]]] = {
    "gross_margin": (("gross_profit", "revenue"), (), ()),
    "operating_margin": (("operating_income", "revenue"), (), ()),
    "net_margin": (("net_income", "revenue"), (), ()),
    "fcf_margin": (("free_cash_flow", "revenue"), (), ()),
    "revenue_growth": (("revenue",), ("revenue",), ()),
    "net_income_growth": (("net_income",), ("net_income",), ()),
    "eps_growth": (("eps_diluted",), ("eps_diluted",), ()),
    "return_on_equity": (("net_income", "stockholders_equity"), (), ("stockholders_equity",)),
    "return_on_assets": (("net_income", "total_assets"), (), ("total_assets",)),
    "effective_tax_rate": (("income_tax", "pretax_income"), (), ()),
    "payout_ratio": (("dividends_paid", "net_income"), (), ()),
    "current_ratio": (("total_current_assets", "total_current_liabilities"), (), ()),
    "debt_to_equity": (("total_debt", "stockholders_equity"), (), ()),
    "liabilities_to_assets": (("total_liabilities", "total_assets"), (), ()),
}


def _value(cells: Mapping[str, Cell], key: str) -> float | None:
    cell = cells.get(key)
    return None if cell is None else cell.value


def _over(top: float | None, bottom: float | None) -> float | None:
    """``top / bottom``; a ratio over nothing or a negative base means nothing."""
    if top is None or bottom is None or bottom <= 0:
        return None
    return round(top / bottom, 6)


def _growth(now: float | None, before: float | None) -> float | None:
    ratio = _over(now, before)
    return None if ratio is None else round(ratio - 1, 6)


def _year_before(key: str) -> str:
    head, _, quarter = key.partition("Q")
    return f"{head[:-4]}{int(head[-4:]) - 1}" + (f"Q{quarter}" if quarter else "")


def ratio_rows(data: CompanyData, period: str) -> list[Row]:
    """Each period's figures of all three statements, and the ratios of them."""
    income = {r.key: r for r in statement_rows(data, "income", period)}
    cash = {r.key: r for r in statement_rows(data, "cash_flow", period)}
    balance = {r.key: r for r in statement_rows(data, "balance", period)}
    out = []
    for key, row in income.items():
        cells = dict(balance[key].cells if key in balance else {})
        flow = cash[key].cells if key in cash else {}
        cells.update(flow)
        cells.update(row.cells)
        before = income.get(_year_before(key))
        then = before.cells if before else {}
        opening = balance.get(_year_before(key))
        averages = {}
        for name in ("total_equity", "stockholders_equity", "total_assets"):
            now = _value(cells, name)
            past = _value(opening.cells, name) if opening else None
            averages[name] = (now + past) / 2 if now is not None and past is not None else None
        revenue, net = _value(cells, "revenue"), _value(cells, "net_income")
        yearly = period != "quarterly"
        results = {
            "gross_margin": _over(_value(cells, "gross_profit"), revenue),
            "operating_margin": _over(_value(cells, "operating_income"), revenue),
            "net_margin": _over(net, revenue),
            "fcf_margin": _over(_value(cells, "free_cash_flow"), revenue),
            "revenue_growth": _growth(revenue, _value(then, "revenue")),
            "net_income_growth": _growth(net, _value(then, "net_income")),
            "eps_growth": _growth(_value(cells, "eps_diluted"), _value(then, "eps_diluted")),
            "return_on_equity": _over(net, averages["stockholders_equity"]) if yearly else None,
            "return_on_assets": _over(net, averages["total_assets"]) if yearly else None,
            "effective_tax_rate": _over(_value(cells, "income_tax"), _value(cells, "pretax_income")),
            "payout_ratio": _over(_value(flow, "dividends_paid"), net),
            "current_ratio": _over(_value(cells, "total_current_assets"),
                                   _value(cells, "total_current_liabilities")),
            "debt_to_equity": _over(_value(cells, "total_debt"),
                                    _value(cells, "stockholders_equity")),
            "liabilities_to_assets": _over(_value(cells, "total_liabilities"),
                                           _value(cells, "total_assets")),
        }
        past, laid = opening.cells if opening else {}, Row(key, row.start, row.end, {})
        for name, value in results.items():
            now, earlier, same_day = _RATIO_PARTS[name]
            parts = ([(k, cells.get(k)) for k in now] + [(k, then.get(k)) for k in earlier]
                     + [(k, past.get(k)) for k in same_day])
            if value is None:
                needs = tuple(dict.fromkeys(k for k, c in parts if c is None or c.value is None))
                if not yearly and same_day:
                    laid.gaps[name] = ("only_yearly", ())
                else:
                    laid.gaps[name] = ("needs_parts", needs) if needs else ("base_not_positive", ())
                continue
            used = [c for _, c in parts if c]
            doubt = tuple(f for f in ("suspect", "restated") if any(f in c.flags for c in used))
            laid.cells[name] = Cell(
                value, row.start, row.end,
                tuple(dict.fromkeys(a for c in used for a in c.accessions)), (*doubt, "derived"))
        out.append(laid)
    return out


@method(
    "ratios",
    title="Financial ratios",
    params=[
        _COMPANY,
        Param("period", default="annual", choices=PERIODS),
        Param("cursor"),
        Param("limit", "int", default=12, minimum=1, maximum=200),
    ],
    cache=cache.LIST,
)
def ratios(ctx: Context, company: str, period: str, cursor: str | None, limit: int) -> Dataset:
    data = load(ctx, company)
    everything = ratio_rows(data, period)
    _require(everything, data, period)
    rows, following = _page(everything, cursor, limit)
    table = Dataset(
        "ratios", f"{data.entity['name']}: ratios, {period}",
        _period_columns() + [Column(k, label, kind) for k, label, kind in _RATIOS],
        entity=data.entity,
    )
    table.next = following
    _emit(table, data, rows, period, [k for k, _, _ in _RATIOS])
    table.drop_empty_columns()
    return table


# --- key stats ---------------------------------------------------------------

_KEY_FIGURES = (
    ("revenue", "Revenue", "money"), ("net_income", "Net income", "money"),
    ("eps_diluted", "EPS, diluted", "per_share"),
    ("operating_cash_flow", "Cash from operations", "money"),
    ("free_cash_flow", "Free cash flow", "money"),
    ("dividends_per_share", "Dividends per share, last fiscal year", "per_share"),
    ("gross_margin", "Gross margin", "percent"),
    ("operating_margin", "Operating margin", "percent"),
    ("net_margin", "Net margin", "percent"),
    ("revenue_growth", "Revenue growth", "percent"),
    ("return_on_equity", "Return on equity", "percent"),
    ("cash", "Cash and equivalents", "money"), ("total_debt", "Total debt", "money"),
    ("total_assets", "Total assets", "money"),
    ("stockholders_equity", "Shareholders' equity", "money"),
    ("debt_to_equity", "Debt to equity", "ratio"),
)


def _shares_outstanding(data: CompanyData, since: date, balance: Row | None) -> Cell | None:
    """The cover page's latest share count, else the balance sheet's."""
    by_period = data.concepts.get("dei:EntityCommonStockSharesOutstanding", {}).get("shares", {})
    latest = max(by_period.items(), key=lambda item: item[0][1], default=None)
    if latest and (latest[0][1] - since).days > -30:
        item = latest[1]
        return Cell(item.value, None, latest[0][1], (item.fact.accession,), item.fact.flags)
    return balance.cells.get("shares_outstanding") if balance else None


@method("key_stats", title="Key figures", params=[_COMPANY], cache=cache.LIST)
def key_stats(ctx: Context, company: str) -> Dataset:
    data = load(ctx, company)
    annual = statement_rows(data, "income", "annual")
    trailing = statement_rows(data, "income", "ttm")
    period = "ttm" if trailing and (not annual or trailing[0].end >= annual[0].end) else "annual"
    rows = trailing if period == "ttm" else annual
    _require(rows, data, period)
    head = rows[0]
    cells, gaps = dict(head.cells), dict(head.gaps)
    cash = statement_rows(data, "cash_flow", period)
    if cash and cash[0].end == head.end:
        cells, gaps = {**cash[0].cells, **cells}, {**cash[0].gaps, **gaps}
    sheets = statement_rows(data, "balance", "annual" if period == "annual" else "quarterly")
    sheet = sheets[0] if sheets else None
    if sheet:
        cells, gaps = {**sheet.cells, **cells}, {**sheet.gaps, **gaps}
    for row in ratio_rows(data, period):
        if row.key == head.key:
            cells.update(row.cells)
            gaps.update(row.gaps)
    # Per-share values are never summed into a trailing figure.
    declared = annual[0].cells.get("dividends_per_share") if annual else None
    if declared:
        cells["dividends_per_share"] = declared
    shares = _shares_outstanding(data, head.end, sheet)
    if shares:
        cells["shares_outstanding"] = shares
    table = Dataset(
        "key_stats", f"{data.entity['name']}: key figures",
        [
            Column("basis", "Basis"),
            Column("period_end", "Period end", "date"),
            Column("balance_date", "Balance sheet date", "date"),
            Column("fiscal_year", "Fiscal year or quarter"),
            *(Column(k, label, kind) for k, label, kind in _KEY_FIGURES),
            Column("shares_outstanding", "Shares outstanding", "shares"),
        ],
        entity=data.entity, currency=data.currency,
    )
    keys = [k for k, _, _ in _KEY_FIGURES] + ["shares_outstanding"]
    values = {
        "basis": "trailing twelve months" if period == "ttm" else "fiscal year",
        "period_end": head.end,
        "balance_date": sheet.end if sheet else None,
        "fiscal_year": head.key,
        **{k: cells[k].value for k in keys if k in cells},
    }
    accessions = dict.fromkeys(a for k in keys if k in cells for a in cells[k].accessions)
    src = [i for a in accessions if (i := data.source(table, a)) is not None]
    if data.lag:
        table.warn(data.lag)
    if data.read:
        table.cleaned("read_from_filing", len(data.read), "SEC's data feed lacks them, so their "
                      f"figures come from the filings themselves: {', '.join(data.read)}")
    table.add_row(head.key, values, src=src,
                  flags={k: cells[k].flags for k in keys if k in cells and cells[k].flags},
                  cells=_told(table, data, Row(head.key, head.start, head.end, cells, gaps),
                              keys, period))
    return table


# --- point in time -----------------------------------------------------------


def _metrics() -> dict[str, str]:
    """Each figure a series can be asked for, and its statement."""
    out = {line.key: "income" for line in INCOME}
    out.update({line.key: "balance" for line in BALANCE if line.key not in _HIDDEN})
    out.update({line.key: "cash_flow" for line in CASH_FLOW if line.key != "net_income"})
    out.update(total_debt="balance", free_cash_flow="cash_flow")
    return out


@method(
    "fundamental_series",
    title="A figure by the day it became public",
    params=[
        _COMPANY,
        Param("metric", required=True, description="a column of income, balance or cash_flow"),
        Param("period", default="quarterly", choices=PERIODS),
        Param("start_date", "date", description="public on or after"),
    ],
    cache=cache.LIST,
)
def fundamental_series(
    ctx: Context, company: str, metric: str, period: str, start_date: str | None
) -> Dataset:
    statement = _metrics().get(metric)
    if statement is None:
        raise bad_request(f"metric: one of {', '.join(sorted(_metrics()))}")
    data = load(ctx, company)
    rows = statement_rows(data, statement, period, first=True)
    _require(rows, data, period)
    points: dict[date, tuple[Row, Cell]] = {}
    for row in sorted(rows, key=lambda r: r.end):
        cell = row.cells.get(metric)
        if cell is None or cell.value is None:
            continue
        filed = [data.filings[a][1] for a in cell.accessions if a in data.filings]
        if not filed or any(day is None for day in filed):
            continue
        # Public only once every filing it is made of was; a later period wins the day.
        points[max(filed)] = (row, cell)  # type: ignore[type-var]
    if not points:
        raise no_data(f"{data.entity['name']} does not report {metric}")
    lines = {line.key: line for line in STATEMENTS[statement][2]}
    kind = lines[metric].type if metric in lines else "money"
    unit = layout.unit_of(data, lines[metric]) if metric in lines else data.currency
    table = Dataset(
        "fundamental_series", f"{data.entity['name']}: {metric}, {period}, as first reported",
        [
            Column("date", "Public on", "date", description="filing date"),
            Column("value", lines[metric].label if metric in lines else metric, kind, unit=unit),
            Column("period", "Period"),
            Column("period_end", "Period end", "date"),
        ],
        entity=data.entity, currency=data.currency,
    )
    for day, (row, cell) in sorted(points.items()):
        if start_date and day.isoformat() < start_date:
            continue
        src = [i for a in cell.accessions if (i := data.source(table, a)) is not None]
        table.add_row(
            day.isoformat(),
            {"date": day, "value": cell.value, "period": _row_key(row, period),
             "period_end": row.end},
            src=src, flags={"value": cell.flags} if cell.flags else None,
        )
    return table
