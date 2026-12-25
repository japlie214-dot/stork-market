"""One company's companyfacts, cleaned: splits, de-duplication and its calendar."""

from __future__ import annotations

import logging
import threading
import time
from collections import Counter, OrderedDict
from collections.abc import Iterable
from dataclasses import dataclass, field, replace
from datetime import date
from statistics import median
from typing import Any

from rustbar_edgar import company as companies, filings as provenance, guard
from rustbar_edgar.clean import facts as factual, own_lines, scale, splits as splitting
from rustbar_edgar.clean.calendar import FiscalCalendar
from rustbar_edgar.clean.facts import subtotals
from rustbar_edgar.clean.values import clean_text, parse_number, to_date
from rustbar_edgar.context import Context
from rustbar_edgar.errors import no_data
from rustbar_edgar.methods._lines import CASH_FLOW

log = logging.getLogger("rustbar_edgar")

_SHARE_COUNTS = (
    "us-gaap:WeightedAverageNumberOfSharesOutstandingBasic",
    "us-gaap:WeightedAverageNumberOfDilutedSharesOutstanding",
    "ifrs-full:WeightedAverageShares",
    "ifrs-full:AdjustedWeightedAverageShares",
)
_SPLIT_RATIO = "us-gaap:StockholdersEquityNoteStockSplitConversionRatio1"
#: The totals that show a filing presented a balance sheet for a date.
_SHEET_TOTALS = frozenset({
    "us-gaap:LiabilitiesAndStockholdersEquity", "ifrs-full:EquityAndLiabilities",
    "us-gaap:Assets", "ifrs-full:Assets",
})

type Concepts = dict[str, dict[str, dict[tuple[date | None, date], factual.Resolved]]]


@dataclass
class CompanyData:
    entity: dict[str, object]
    cik: int
    calendar: FiscalCalendar
    #: concept -> {(start, end): Resolved} per unit; start is None for instants.
    concepts: Concepts
    #: Balances as of the last filing that presented that date's balance sheet.
    sheet: Concepts
    labels: dict[str, str]
    currency: str
    splits: list[splitting.Split]
    #: accession -> (form, filed, latest period end)
    filings: dict[str, tuple[str, date | None, date]] = field(default_factory=dict)
    #: accession -> the registrant that filed it, where an earlier one did.
    filers: dict[str, int] = field(default_factory=dict)
    #: Why the figures may not reach the company's latest report.
    lag: str | None = None
    #: Reports SEC's companyfacts lacks, read from the filings themselves.
    read: list[str] = field(default_factory=list)
    #: accession -> how many facts SEC's data has of it.
    counts: dict[str, int] = field(default_factory=dict)
    #: Lines the company's own statement does not have: looked for there, not only in SEC's data.
    unstated: frozenset[str] = frozenset()
    collapsed: int = 0
    restated: int = 0
    adjusted: int = 0

    def source(self, table: Any, accession: str) -> int | None:
        found = self.filings.get(accession)
        if found is None:
            return None
        form, filed, period = found
        return table.source(
            accession, form, filed, period,
            provenance.filing_url(self.filers.get(accession, self.cik), accession),
        )


def _is_currency(unit: str) -> bool:
    return len(unit) == 3 and unit.isalpha() and unit.isupper()


def build(found: Any, entity_facts: Any, more: Iterable[factual.Fact] = ()) -> CompanyData:
    """``found`` is the edgartools ``Company``, ``entity_facts`` its ``EntityFacts``;
    ``more`` are facts of reports those lack."""
    raw: list[factual.Fact] = []
    labels: dict[str, str] = {}
    for item in entity_facts.get_all_facts():
        fact = factual.from_entity_fact(item)
        if fact is None:
            continue
        # Proxy statements repeat results rounded, for pay tables: not accounts.
        if "14A" in fact.form or "14C" in fact.form:
            continue
        if fact.unit.endswith("/shares"):
            fact = replace(fact, unit=f"{fact.unit.removesuffix('/shares')} per share")
        raw.append(fact)
        if fact.label:
            labels.setdefault(fact.concept, fact.label)
    for fact in more:
        raw.append(fact)
        if fact.label:
            labels.setdefault(fact.concept, fact.label)
    if not raw:
        raise no_data("SEC has no XBRL facts for this company")

    share_facts = [f for f in raw if f.concept in _SHARE_COUNTS]
    ratios = [
        (f.end, float(f.value))
        for f in raw
        if f.concept == _SPLIT_RATIO and isinstance(f.value, (int, float))
    ]
    splits = splitting.find_splits(share_facts, ratios)
    adjusted_facts, adjusted = splitting.adjust_facts(raw, splits)
    _flag_scale_slips(adjusted_facts)
    resolved, stats = factual.dedupe(adjusted_facts)

    concepts = _index(resolved)
    presented: dict[date, date] = {}
    for fact in raw:
        if fact.concept in _SHEET_TOTALS and fact.filed:
            presented[fact.end] = max(fact.filed, presented.get(fact.end, fact.filed))
    balances, _ = factual.dedupe(
        f for f in adjusted_facts
        if f.start is None and (f.filed or date.min) <= presented.get(f.end, date.max)
    )

    money: Counter[str] = Counter(f.unit for f in raw if _is_currency(f.unit))
    year_end = getattr(found.data, "fiscal_year_end", None)
    data = CompanyData(
        entity=companies.entity_of(found),
        cik=int(found.cik),
        calendar=FiscalCalendar.from_periods(
            year_end, ((f.start, f.end, f.form) for f in raw if f.start)
        ),
        concepts=concepts,
        sheet=_index(balances),
        labels=labels,
        currency=money.most_common(1)[0][0] if money else "USD",
        splits=splits,
        collapsed=stats.collapsed,
        restated=stats.restated,
        adjusted=adjusted,
    )
    data.filings = _filings_of(raw)
    data.counts = Counter(f.accession for f in raw if f.accession)
    data.filers = _earlier_filers(found)
    return data


def _earlier_filers(found: Any) -> dict[str, int]:
    """Who filed what a company took over from the registrant it succeeded.

    Its history is among the facts, but SEC keeps those filings under the
    earlier CIK (Exxon Mobil Corp before ExxonMobil Holdings), and a link with
    the new one leads nowhere.
    """
    out: dict[str, int] = {}
    earlier = getattr(found, "predecessor", None)
    while earlier is not None:
        facts = earlier.get_facts()
        for fact in facts.get_all_facts() if facts else ():
            if fact.accession:
                out[fact.accession] = int(earlier.cik)
        earlier = earlier.predecessor
    return out


def _flag_scale_slips(facts: list[factual.Fact]) -> None:
    """Mark share counts entered in thousands or millions too few or too many."""
    counts = [
        index
        for index, f in enumerate(facts)
        if f.concept in _SHARE_COUNTS and isinstance(f.value, (int, float))
    ]
    for found in scale.far_from_usual([float(facts[i].value) for i in counts]):  # type: ignore[arg-type]
        fact = facts[counts[found]]
        facts[counts[found]] = replace(fact, flags=(*fact.flags, "suspect"))


def _filings_of(raw: list[factual.Fact]) -> dict[str, tuple[str, date | None, date]]:
    """``accession -> (form, filed, period the filing reports)``.

    The period is where its longer flows end: cover-page facts, subsequent
    events and dividends declared are all dated after it.
    """
    filed: dict[str, tuple[str, date | None]] = {}
    flows: dict[str, date] = {}
    other: dict[str, date] = {}
    for fact in raw:
        if not fact.accession:
            continue
        filed.setdefault(fact.accession, (fact.form, fact.filed))
        usual = not fact.concept.startswith("dei:")
        long = usual and fact.start is not None and (fact.end - fact.start).days >= 75
        into = flows if long else other
        # Cover-page dates count only when a filing has nothing else.
        if long or usual or fact.accession not in into:
            into[fact.accession] = max(fact.end, into.get(fact.accession, fact.end))
    return {
        accession: (form, day, flows.get(accession) or other[accession])
        for accession, (form, day) in filed.items()
    }


def _index(resolved: list[factual.Resolved]) -> Concepts:
    concepts: Concepts = {}
    for item in resolved:
        fact = item.fact
        by_unit = concepts.setdefault(fact.concept, {})
        by_unit.setdefault(fact.unit, {})[(fact.start, fact.end)] = item
    return concepts


#: Taxonomies companyfacts holds; a company's own names are not in it either.
_STANDARD = ("us-gaap", "ifrs-full", "dei", "srt")
#: Reports read from their own documents when SEC's data lacks them.
_MOST_READ = 5


def _absent(found: Any, data: CompanyData) -> list[Any]:
    """The reports SEC's companyfacts lacks, newest first."""
    listed = found.get_filings(
        form=["10-K", "10-Q", "20-F", "40-F"], amendments=False, trigger_full_load=False
    )
    out = []
    for index in range(min(len(listed) if listed is not None else 0, 2 * _MOST_READ)):
        filing = listed.get_filing_at(index)
        if missing_report(data, filing.form, filing.filing_date, filing.accession_no):
            out.append(filing)
    return out[:_MOST_READ]


def _unit(unit: dict[str, Any] | None) -> str:
    """An XBRL unit as companyfacts writes it: USD, shares, USD per share."""
    measures = (unit or {}).get("definition") or {}
    name = lambda part: "*".join(m.rpartition("}")[2].rpartition(":")[2] for m in part)  # noqa: E731
    over, under = name(measures.get("numerator") or []), name(measures.get("denominator") or [])
    if under == "shares":
        return f"{over} per share"
    return f"{over}/{under}" if under else over


def facts_of(xbrl: Any, accession: str, form: str, filed: date) -> list[factual.Fact]:
    """A filing's own figures for the whole company, as companyfacts would hold them."""
    out = []
    for item in xbrl._facts.values():
        concept = item.element_id.replace("_", ":", 1) if ":" not in item.element_id else item.element_id
        context = xbrl.contexts.get(item.context_ref)
        if (item.numeric_value is None or item.is_nil or context is None or context.dimensions
                or concept.partition(":")[0] not in _STANDARD):
            continue
        period = context.period
        start = to_date(period.get("startDate"))
        end = to_date(period.get("endDate") or period.get("instant"))
        if end is None:
            continue
        places = str(item.decimals or "")
        element = xbrl.element_catalog.get(concept.replace(":", "_", 1))
        labels = getattr(element, "labels", None) or {}
        out.append(factual.Fact(
            concept, parse_number(item.numeric_value), end, start,
            unit=_unit(xbrl.units.get(item.unit_ref)), accession=accession, form=form, filed=filed,
            decimals=int(places) if places.lstrip("-").isdigit() else None,
            label=next((clean_text(v) or "" for k, v in labels.items() if k.endswith("/label")), ""),
        ))
    return out + _by_product(xbrl, accession, form, filed, {(f.concept, f.start, f.end) for f in out})


#: Lines some companies give only by product: products and services, or what they sell and lease.
_COSTS = ("us-gaap:CostOfRevenue", "us-gaap:CostOfGoodsAndServicesSold", "us-gaap:CostOfGoodsSold",
          "ifrs-full:CostOfSales")
_REVENUES = ("us-gaap:Revenues", "us-gaap:RegulatedAndUnregulatedOperatingRevenue",
             "us-gaap:RevenueFromContractWithCustomerExcludingAssessedTax", "ifrs-full:Revenue")
_PRODUCT = ("srt:ProductOrServiceAxis", "us-gaap:ProductOrServiceAxis", "ifrs-full:ProductsAndServicesAxis")


def _by_product(
    xbrl: Any, accession: str, form: str, filed: date, whole: set[tuple]
) -> list[factual.Fact]:
    """Totals the income statement shows only as its products: GE's, Workday's, Toyota's
    cost of sales. companyfacts has no figure that is told of a part, so none of them."""
    face: set[str] = set()
    for shown in xbrl.get_all_statements():
        if shown.get("type") == "IncomeStatement":
            tree = xbrl.presentation_trees.get(shown.get("role"))
            face |= {n.replace("_", ":", 1) for n in tree.all_nodes} if tree else set()
    parts: dict[tuple, dict[str, float]] = {}
    for item in xbrl._facts.values():
        concept = item.element_id.replace("_", ":", 1) if ":" not in item.element_id else item.element_id
        context = xbrl.contexts.get(item.context_ref)
        if concept not in _COSTS + _REVENUES or concept not in face or item.numeric_value is None or context is None:
            continue
        dims = {k.replace("_", ":", 1): v.replace("_", ":", 1) for k, v in context.dimensions.items()}
        start, end = to_date(context.period.get("startDate")), to_date(context.period.get("endDate"))
        if len(dims) != 1 or next(iter(dims)) not in _PRODUCT or start is None or end is None:
            continue
        member = next(iter(dims.values()))
        if member in face and (concept, start, end) not in whole:
            key = (concept, start, end, _unit(xbrl.units.get(item.unit_ref)))
            parts.setdefault(key, {})[member] = item.numeric_value
    out = []
    for (concept, start, end, unit), amounts in parts.items():
        sums = subtotals(amounts)
        kept = [v for m, v in amounts.items() if m not in sums]
        if len(kept) > 1:
            out.append(factual.Fact(concept, parse_number(sum(kept)), end, start, unit=unit,
                                    accession=accession, form=form, filed=filed, flags=("derived",)))
    return out


def _costs_by_product(found: Any, data: CompanyData) -> list[Any]:
    """Filings to read for a cost of revenue companyfacts lacks: the newest annual report,
    the one that goes on where its three years end, and the quarters since."""
    def years(concepts: Iterable[str]) -> set[date]:
        return {end for c in concepts for u in data.concepts.get(c, {}).values()
                for start, end in u if start and 340 <= (end - start).days <= 385}

    newest = max(years(_REVENUES), default=None)
    # Banks and insurers have no cost of revenue to look for.
    if newest is None or newest in years(_COSTS) or any(
            f"us-gaap:{c}" in data.concepts for c in (
                "Deposits", "NoninterestIncome", "PolicyholderBenefitsAndClaimsIncurredNet")):
        return []
    listed = found.get_filings(
        form=["10-K", "10-Q", "20-F"], amendments=False, trigger_full_load=False)
    recent = [listed.get_filing_at(i) for i in range(min(len(listed) if listed is not None else 0, 16))]
    reports = [f for f in recent if f.form != "10-Q"]
    return reports[:1] + reports[3:4] + [f for f in recent if f.form == "10-Q"][:3]


def _read_filing(ctx: Context, filing: Any) -> dict[str, list[list[Any]]] | None:
    """A report's own figures and the lines of its investing section, read once for good."""
    from edgar.xbrl import XBRL

    def build_one() -> dict[str, list[list[Any]]]:
        xbrl = XBRL.from_filing(filing)
        if xbrl is None:
            raise ValueError("no XBRL")
        return {
            "facts": [[f.concept, f.value, f.end, f.start, f.unit, f.decimals, f.label, list(f.flags)]
                      for f in facts_of(xbrl, "", "", filing.filing_date)],
            "investing": [[x.concept, x.label, x.unit, [[a, b, v] for (a, b), v in x.spent.items()]]
                          for x in own_lines.investing_lines(xbrl, _unit)],
        }

    ctx.progress(1, 3, f"{filing.form} {filing.filing_date}")
    try:
        return ctx.cached(["facts-of-filing", 3, filing.accession_no], build_one)
    except Exception as exc:
        ctx.check()
        log.warning("Could not read %s: %s", filing.accession_no, exc)
        ctx.no_store()
        return None


#: What SEC's data calls capital spending, when it has it.
_CAPEX = tuple(c for c in {line.key: line for line in CASH_FLOW}["capital_expenditures"].concepts
               if not c.startswith("own:"))
_CASH = ("us-gaap:NetCashProvidedByUsedInOperatingActivities",
         "ifrs-full:CashFlowsFromUsedInOperatingActivities")


def _amounts(data: CompanyData, concepts: Iterable[str]) -> dict[tuple[date, date], float]:
    """The first of ``concepts`` that has a figure, for each period."""
    out: dict[tuple[date, date], float] = {}
    for concept in concepts:
        for (start, end), item in data.concepts.get(concept, {}).get(data.currency, {}).items():
            if start and isinstance(item.fact.value, (int, float)):
                out.setdefault((start, end), float(item.fact.value))
    return out


def _own_spending(ctx: Context, found: Any, data: CompanyData) -> tuple[list[factual.Fact], bool]:
    """``(capital spending from the company's own lines, whether its statement has any)``.

    Reads the annual reports of the years without a figure, three years apart as each
    shows three, one more to where the standard name still was, and the newest quarters.
    """
    def years(amounts: Iterable[tuple[date, date]]) -> set[date]:
        return {end for start, end in amounts if 340 <= (end - start).days <= 385}

    known = _amounts(data, _CAPEX)
    shown = years(_amounts(data, _CASH))
    blank = shown - years(known)
    if not shown or max(shown) not in blank:
        return [], True
    forms = ["10-K", "10-Q", "20-F", "40-F"]

    def reports(everything: bool) -> list[Any]:
        listed = found.get_filings(form=forms, amendments=False, trigger_full_load=everything)
        return [listed.get_filing_at(i) for i in range(min(len(listed) if listed is not None else 0, 80))]

    recent = reports(False)
    annual = [f for f in recent if f.form != "10-Q"]
    if len(annual) < min(len(blank), _OWN_REACH):
        # A bank's thousand newest filings are a year of notes: the rest of its list has the reports.
        recent = reports(True)
        annual = [f for f in recent if f.form != "10-Q"]
    quarters = [f for f in recent if f.form == "10-Q"][:3]
    read: list[tuple[Any, list[own_lines.OwnLine]]] = []

    def lines_of(filing: Any) -> list[own_lines.OwnLine]:
        got = _read_filing(ctx, filing)
        out = [own_lines.OwnLine(concept, label or "", {
            (to_date(a), to_date(b)): v for a, b, v in spent}, unit)  # type: ignore[misc]
            for concept, label, unit, spent in (got or {}).get("investing", [])
            if unit == data.currency]
        if out:
            read.append((filing, out))
        return out

    left = set(blank)
    for filing in annual[:_OWN_REACH]:
        if not left:
            break
        period = to_date(filing.period_of_report) or to_date(filing.filing_date)
        # Years a later report already showed need no reading again.
        if period not in left and not any(abs((period - y).days) < 10 for y in left):
            continue
        lines = lines_of(filing)
        left -= {end for line in lines for _, end in line.spent}
        if lines and read[1:] and not own_lines.capital_spending(lines, known):
            # The report after it shares two years, and may print the line plainly.
            lines_of(annual[annual.index(filing) - 1])
        if not lines and read:
            break
        if len(read) == 1 and not own_lines.capital_spending(lines, known):
            # The newest report has no such line: a bank's or an insurer's need no more reading.
            return [], False
    for filing in quarters:
        lines_of(filing)
    if not read:
        return [], True

    proven: frozenset[str] = frozenset()
    for _, lines in reversed(read):
        if some := own_lines.proven(lines, known):
            proven = frozenset(x.concept for x in some)
            break
    # A name one report prints plainly is the same line in the others: Shell's "Capital
    # expenditure" is elsewhere only "purchase of other long-term assets".
    named = frozenset(x.concept for _, lines in read
                      for x in own_lines.capital_spending(lines, known, proven))
    facts: list[factual.Fact] = []
    for filing, lines in read:
        chosen = (own_lines.capital_spending(lines, known, proven)
                  or [x for x in lines if x.concept in named])
        for start, end in {p for x in chosen for p in x.spent}:
            if (start, end) in known:
                continue
            parts = [x for x in chosen if (start, end) in x.spent]
            facts.append(factual.Fact(
                "own:CapitalExpenditures", parse_number(sum(x.spent[start, end] for x in parts)), end, start,
                unit=parts[0].unit, accession=filing.accession_no, form=filing.form,
                filed=to_date(filing.filing_date), label=" + ".join(x.label for x in parts),
                flags=("own_line", "derived") if len(parts) > 1 else ("own_line",)))
    return facts, bool(facts)


#: Annual reports looked through for lines of the company's own.
_OWN_REACH = 16


def _read_absent(ctx: Context, filings: list[Any]) -> tuple[list[factual.Fact], list[Any]]:
    """``(facts, the filings they are from)`` of reports SEC's companyfacts lacks."""
    facts: list[factual.Fact] = []
    read = []
    for filing in filings:
        got = _read_filing(ctx, filing)
        if got is None:
            continue
        rows = got["facts"]
        facts += [
            factual.Fact(concept, value, to_date(end), to_date(start), unit=unit,  # type: ignore[arg-type]
                         accession=filing.accession_no, form=filing.form,
                         filed=to_date(filing.filing_date), decimals=places, label=label or "",
                         flags=tuple(flags))
            for concept, value, end, start, unit, places, label, flags in rows
        ]
        read.append(filing)
    return facts, read


def _lag(found: Any, data: CompanyData) -> str | None:
    """SEC's companyfacts can trail the filing list, sometimes by a whole report."""
    listed = found.get_filings(
        form=["10-K", "10-Q", "20-F", "40-F"], amendments=False, trigger_full_load=False
    )
    latest = None if listed is None else listed.latest()
    if latest is None:
        return None
    return missing_report(data, latest.form, latest.filing_date, latest.accession_no)


def missing_report(data: CompanyData, form: str, filed: date, accession: str) -> str | None:
    """What to say if SEC's data lacks this newest report, or nearly all of it."""
    if accession in data.filings:
        # A report can be there by name only: TSMC's 20-F of 2026 has 2 facts,
        # the year before 705.
        others = [n for a, n in data.counts.items()
                  if a != accession and data.filings.get(a, ("",))[0] == form]
        if not others or data.counts.get(accession, 0) * 10 >= median(others):
            return None
        return (f"SEC's XBRL data has almost nothing of the {form} filed "
                f"{filed}; these figures end before it.")
    # Of the reports only: a later prospectus has a few facts and no figures.
    newest = max((when for kind, when, _ in data.filings.values()
                  if when and kind.startswith(("10-K", "10-Q", "20-F", "40-F"))), default=None)
    if newest is None or filed <= newest:
        return None
    return (f"SEC's XBRL data does not yet include the {form} filed "
            f"{filed}; these figures end before it.")


#: Companies kept ready, newest last: a page that compares some asks for all at once.
_KEPT = 6
#: Seconds before SEC is asked again for a company's facts.
_FRESH = 600.0

_lock = threading.Lock()
_recent: OrderedDict[int, tuple[float, CompanyData]] = OrderedDict()
#: One reading a company at a time; who asks meanwhile gets the same.
_reading: dict[int, threading.Lock] = {}


def _kept(cik: int) -> CompanyData | None:
    with _lock:
        read, data = _recent.get(cik, (0.0, None))
        if data is None or time.monotonic() - read > _FRESH:
            return None
        _recent.move_to_end(cik)
        return data


def load(ctx: Context, company: str) -> CompanyData:
    from edgar.entity.entity_facts import clear_company_facts_cache, get_company_facts

    found = companies.resolve(company)
    cik = int(found.cik)
    ctx.progress(1, 3, "reading company facts")
    with _lock:
        turn = _reading.setdefault(cik, threading.Lock())
    with turn:
        ctx.check()
        data = None if ctx.refresh else _kept(cik)
        if data is not None:
            return data
        # edgartools would answer with what it read first for as long as it runs.
        clear_company_facts_cache()
        facts = get_company_facts(cik)
        if facts is None:
            raise no_data(f"SEC has no XBRL facts for {found.name}")
        ctx.check()
        ctx.progress(2, 3, "cleaning")
        data = build(found, facts)
        absent = _absent(found, data) if guard.documents_allowed() else []
        more, read = _read_absent(ctx, absent) if absent else ([], [])
        if read:
            data = build(found, facts, more)
            data.read = [f"{f.form} {f.filing_date}" for f in read]
        parts = _costs_by_product(found, data) if guard.documents_allowed() else []
        if parts:
            sums = [f for f in _read_absent(ctx, parts)[0] if "derived" in f.flags]
            if sums:
                more = [*more, *sums]
                kept, data = data.read, build(found, facts, more)
                data.read = kept
        if guard.documents_allowed():
            own, stated = _own_spending(ctx, found, data)
            if own:
                kept, data = data.read, build(found, facts, [*more, *own])
                data.read = kept
            elif not stated:
                data.unstated = frozenset({"capital_expenditures"})
        data.lag = _lag(found, data)
        with _lock:
            _recent[cik] = (time.monotonic(), data)
            _recent.move_to_end(cik)
            while len(_recent) > _KEPT:
                _recent.popitem(last=False)
        return data
