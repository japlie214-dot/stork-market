"""Revenue and profit by business segment, product and geography.

These are dimensional facts, which companyfacts leaves out: they come from the
filing's own XBRL, so SEC's document host must be allowed.
"""

from __future__ import annotations

from datetime import date
import re
from collections import Counter
from typing import Any

from rustbar_edgar import cache, company as companies, filings as provenance, guard
from rustbar_edgar.clean import checks as checking, names, values
from rustbar_edgar.clean.calendar import ANNUAL_DAYS, QUARTER_DAYS, days
from rustbar_edgar.clean.facts import subtotals
from rustbar_edgar.context import Context
from rustbar_edgar.dataset import Column, Dataset
from rustbar_edgar.errors import ServiceError, no_data
from rustbar_edgar.registry import Param, method

AXES = {
    "us-gaap:StatementBusinessSegmentsAxis": "Segment",
    "ifrs-full:SegmentsAxis": "Segment",
    "srt:ProductOrServiceAxis": "Product or service",
    "ifrs-full:ProductsAndServicesAxis": "Product or service",
    "srt:StatementGeographicalAxis": "Geography",
    "ifrs-full:GeographicalAreasAxis": "Geography",
}
#: A segment figure may also say it is one of the operating segments.
_OPERATING = ("srt:ConsolidationItemsAxis", "us-gaap:OperatingSegmentsMember")
#: column -> (label, concepts in order of preference)
MEASURES = {
    "revenue": ("Revenue", (
        "us-gaap:Revenues", "us-gaap:RevenueFromContractWithCustomerExcludingAssessedTax",
        "us-gaap:SalesRevenueNet", "ifrs-full:Revenue",
        "ifrs-full:RevenueFromContractsWithCustomers")),
    "cost_of_revenue": ("Cost of revenue", (
        "us-gaap:CostOfRevenue", "us-gaap:CostOfGoodsAndServicesSold", "ifrs-full:CostOfSales")),
    "gross_profit": ("Gross profit", ("us-gaap:GrossProfit", "ifrs-full:GrossProfit")),
    "operating_income": ("Operating income", (
        "us-gaap:OperatingIncomeLoss", "ifrs-full:ProfitLossFromOperatingActivities")),
}


def _name(text: str) -> str:
    """``us-gaap_Revenues`` and ``us-gaap:Revenues`` as one spelling."""
    return text.replace("_", ":", 1) if ":" not in text else text


def _label(xbrl: Any, member: str) -> str:
    element = xbrl.element_catalog.get(member.replace(":", "_", 1))
    labels = getattr(element, "labels", None) or {}
    # The short label is the one printed: "McLane", where the full one is "Mc Lane Company".
    text = next((v for role in ("/terseLabel", "/label") for k, v in labels.items()
                 if k.endswith(role)), None)
    text = text or member.partition(":")[2]
    return values.clean_text(re.sub(r"\s*\[member\]$|Member$", "", text, flags=re.I)) or member


def _day(text: str | None) -> date | None:
    return values.to_date(text)


def _currency(xbrl: Any) -> str:
    """The currency the figures are in; some foreign filers repeat a year in dollars."""
    found: Counter[str] = Counter()
    for fact in xbrl._facts.values():
        measure = (xbrl.units.get(fact.unit_ref) or {}).get("measure") or ""
        if measure.startswith("iso4217:"):
            found[measure.removeprefix("iso4217:")] += 1
    return found.most_common(1)[0][0] if found else "USD"


def _collect(xbrl: Any, bounds: tuple[int, int]) -> tuple[dict, dict]:
    """``(by member, consolidated)``: values by (axis, member, start, end) and by period."""
    order = {c: (m, i) for m, (_, concepts) in MEASURES.items() for i, c in enumerate(concepts)}
    currency = _currency(xbrl)
    members: dict[tuple, dict[str, dict[int, float]]] = {}
    totals: dict[tuple, dict[str, tuple[int, float]]] = {}
    for fact in xbrl._facts.values():
        found = order.get(_name(fact.element_id))
        measure = (xbrl.units.get(fact.unit_ref) or {}).get("measure") or ""
        if measure.startswith("iso4217:") and measure != f"iso4217:{currency}":
            continue
        context = xbrl.contexts.get(fact.context_ref)
        if found is None or context is None or fact.numeric_value is None:
            continue
        start = _day(context.period.get("startDate"))
        end = _day(context.period.get("endDate"))
        if not start or not end or not bounds[0] <= days(start, end) <= bounds[1]:
            continue
        dims = {_name(k): _name(v) for k, v in context.dimensions.items()}
        if dims.get(_OPERATING[0]) == _OPERATING[1]:
            del dims[_OPERATING[0]]
        measure, preference = found
        number = fact.numeric_value
        number = int(number) if float(number).is_integer() else number
        if not dims:
            slot = totals.setdefault((start, end), {})
        elif len(dims) == 1 and next(iter(dims)) in AXES:
            axis, member = next(iter(dims.items()))
            slot = members.setdefault((axis, member, start, end), {})
        else:
            continue
        if not dims:
            if measure not in slot or preference < slot[measure][0]:
                slot[measure] = (preference, number)
        else:
            slot.setdefault(measure, {})[preference] = number
    return members, totals


def _one_measure(
    rows: dict[str, dict[str, dict[int, float]]], whole: dict[str, tuple[int, float]]
) -> tuple[dict[str, dict[str, float]], dict[str, dict[str, float]]]:
    """``(members by one concept a column, those told by another only)``.

    Berkshire's products are its revenues in two groups, and what customers' contracts
    brought in by nine others: one column of both would count most of it twice.
    """
    first: dict[str, dict[str, float]] = {}
    second: dict[str, dict[str, float]] = {}
    for measure in MEASURES:
        by_concept: dict[int, dict[str, float]] = {}
        for member, found in rows.items():
            for preference, number in found.get(measure, {}).items():
                by_concept.setdefault(preference, {})[member] = number
        if not by_concept:
            continue
        total = whole.get(measure, (0, None))[1]

        def off(preference: int) -> tuple[float, int, int]:
            amounts = by_concept[preference]
            sums = subtotals(amounts)
            added = sum(v for m, v in amounts.items() if m not in sums)
            return (round(abs(added - total) / abs(total), 3) if total else 0.0,
                    -len(amounts), preference)

        best = min(by_concept, key=off)
        for preference in sorted(by_concept):
            for member, number in by_concept[preference].items():
                if preference == best:
                    first.setdefault(member, {})[measure] = number
                elif member not in by_concept[best]:
                    second.setdefault(member, {}).setdefault(measure, number)
    return first, {m: f for m, f in second.items() if "revenue" in f}


def _parents(xbrl: Any, members: set[str]) -> set[str]:
    """Members the filing itself shows over others of the table, as Optum over its three."""
    found = set()
    for tree in xbrl.presentation_trees.values():
        for name, node in tree.all_nodes.items():
            if _name(name) in members and any(_name(c) in members for c in node.children):
                found.add(_name(name))
    return found


def segment_table(
    xbrl: Any, period: str, owner: dict[str, object] | None, origin: dict[str, str | None]
) -> Dataset:
    """The breakdown in one filing's XBRL, for its annual or its quarterly periods."""
    bounds = ANNUAL_DAYS if period == "annual" else QUARTER_DAYS
    members, totals = _collect(xbrl, bounds)
    if not members:
        raise no_data(f"the filing reports no {period} segment, product or geography figures")
    name = owner["name"] if owner else "Company"
    currency = _currency(xbrl)
    table = Dataset(
        "segments", f"{name}: segments, {period}",
        [
            Column("breakdown", "Breakdown"), Column("member", "Name"),
            Column("subtotal", "Includes other rows", "bool"),
            Column("start", "Start", "date"), Column("end", "End", "date"),
            *(Column(k, label, "money", unit=currency) for k, (label, _) in MEASURES.items()),
        ],
        entity=owner, currency=currency,
    )
    src = table.add_source(origin)
    groups: dict[tuple, dict[str, dict]] = {}
    for (axis, member, start, end), found in members.items():
        groups.setdefault((axis, start, end), {})[member] = found
    for (axis, start, end), found in sorted(
        groups.items(), key=lambda g: (-g[0][2].toordinal(), AXES[g[0][0]])
    ):
        whole = totals.get((start, end), {})
        rows, contracts = _one_measure(found, whole)
        for kind, part in ((AXES[axis], rows), (f"{AXES[axis]}, from contracts", contracts)):
            revenue = {m: r["revenue"] for m, r in part.items() if "revenue" in r}
            sums = subtotals(revenue) | _parents(xbrl, set(part))
            for member, figures in sorted(part.items(), key=lambda r: -r[1].get("revenue", 0)):
                table.add_row(
                    f"{kind} {_label(xbrl, member)} {end}",
                    {"breakdown": kind, "member": _label(xbrl, member),
                     "subtotal": member in sums, "start": start, "end": end, **figures},
                    src=[src],
                )
            parts = [(1, v) for m, v in revenue.items() if m not in sums]
            if "revenue" in whole and parts and part is rows:
                table.check(checking.identity(
                    f"{kind.lower()} revenue adds to the total", f"{kind} {end}",
                    whole["revenue"][1], parts))
    table.drop_empty_columns()
    return table


@method(
    "segments",
    title="Segments, products and geography",
    params=[
        Param("company", "company", required=True, description="ticker, CIK or name"),
        Param("period", default="annual", choices=("annual", "quarterly")),
    ],
    forms=["10-K", "10-Q", "20-F"],
    cache=cache.LIST,
)
def segments(ctx: Context, company: str, period: str) -> Dataset:
    if not guard.documents_allowed():
        raise ServiceError(
            "identity",
            "Segments are read from the filing itself, and SEC wants a contact name and "
            "e-mail before it serves documents. Set them in Settings, under Data source.",
        )
    from edgar.xbrl import XBRL

    found = companies.resolve(company)
    owner = companies.entity_of(found)
    forms = ["10-K", "20-F"] if period == "annual" else ["10-Q"]
    listed = found.get_filings(form=forms, amendments=False, trigger_full_load=False)
    filing = None if listed is None else listed.latest()
    if filing is None:
        raise no_data(f"{owner['name']} has no {' or '.join(forms)}")
    ctx.progress(1, 2, f"{filing.form} {names.accession(filing.accession_no)}")
    xbrl = XBRL.from_filing(filing)
    if xbrl is None:
        raise no_data(f"{filing.accession_no} has no XBRL")
    return segment_table(xbrl, period, owner, provenance.source_of(filing))
