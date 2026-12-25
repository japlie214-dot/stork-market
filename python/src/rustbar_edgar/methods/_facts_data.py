"""One company's companyfacts, cleaned: splits, de-duplication and its calendar."""

from __future__ import annotations

import threading
from collections import Counter
from dataclasses import dataclass, field, replace
from datetime import date
from statistics import median
from typing import Any

from rustbar_edgar import company as companies, filings as provenance
from rustbar_edgar.clean import facts as factual, scale, splits as splitting
from rustbar_edgar.clean.calendar import FiscalCalendar
from rustbar_edgar.context import Context
from rustbar_edgar.errors import no_data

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
    #: accession -> how many facts SEC's data has of it.
    counts: dict[str, int] = field(default_factory=dict)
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


def build(found: Any, entity_facts: Any) -> CompanyData:
    """``found`` is the edgartools ``Company``, ``entity_facts`` its ``EntityFacts``."""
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


_lock = threading.Lock()
_recent: dict[int, CompanyData] = {}


def load(ctx: Context, company: str) -> CompanyData:
    from edgar.entity.entity_facts import get_company_facts

    found = companies.resolve(company)
    ctx.progress(1, 3, "reading company facts")
    with _lock:
        cached = _recent.get(int(found.cik))
    facts = get_company_facts(int(found.cik))
    if facts is None:
        raise no_data(f"SEC has no XBRL facts for {found.name}")
    ctx.check()
    # edgartools keeps the parsed facts of the last company; so do we, for as long.
    if cached is not None and getattr(cached, "_origin", None) is facts and not ctx.refresh:
        return cached
    ctx.progress(2, 3, "cleaning")
    data = build(found, facts)
    data.lag = _lag(found, data)
    data._origin = facts  # type: ignore[attr-defined]
    with _lock:
        _recent.clear()
        _recent[data.cik] = data
    return data
