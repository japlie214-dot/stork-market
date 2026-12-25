"""Revenue and profit by business segment, product and geography.

These are dimensional facts, which companyfacts leaves out: they come from the
filing's own XBRL, so SEC's document host must be allowed.
"""

from __future__ import annotations

from datetime import date
from itertools import combinations
from typing import Any

from rustbar_edgar import cache, company as companies, filings as provenance, guard
from rustbar_edgar.clean import checks as checking, names, values
from rustbar_edgar.clean.calendar import ANNUAL_DAYS, QUARTER_DAYS, days
from rustbar_edgar.context import Context
from rustbar_edgar.dataset import Column, Dataset
from rustbar_edgar.errors import ServiceError, no_data
from rustbar_edgar.registry import Param, method

AXES = {
    "us-gaap:StatementBusinessSegmentsAxis": "Segment",
    "ifrs-full:SegmentsAxis": "Segment",
    "srt:ProductOrServiceAxis": "Product or service",
    "srt:StatementGeographicalAxis": "Geography",
}
#: A segment figure may also say it is one of the operating segments.
_OPERATING = ("srt:ConsolidationItemsAxis", "us-gaap:OperatingSegmentsMember")
#: column -> (label, concepts in order of preference)
MEASURES = {
    "revenue": ("Revenue", (
        "us-gaap:Revenues", "us-gaap:RevenueFromContractWithCustomerExcludingAssessedTax",
        "us-gaap:SalesRevenueNet", "ifrs-full:Revenue")),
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
    text = next((v for k, v in labels.items() if k.endswith("/label")), None)
    text = text or member.partition(":")[2]
    return values.clean_text(text.removesuffix(" [Member]").removesuffix("Member")) or member


def _day(text: str | None) -> date | None:
    return values.to_date(text)


def _collect(xbrl: Any, bounds: tuple[int, int]) -> tuple[dict, dict]:
    """``(by member, consolidated)``: values by (axis, member, start, end) and by period."""
    order = {c: (m, i) for m, (_, concepts) in MEASURES.items() for i, c in enumerate(concepts)}
    members: dict[tuple, dict[str, tuple[int, float]]] = {}
    totals: dict[tuple, dict[str, tuple[int, float]]] = {}
    for fact in xbrl._facts.values():
        found = order.get(_name(fact.element_id))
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
        if measure not in slot or preference < slot[measure][0]:
            slot[measure] = (preference, number)
    return members, totals


def _subtotals(amounts: dict[str, float]) -> set[str]:
    """Members that are the sum of others on the same axis (Products over iPhone, Mac...)."""
    found: set[str] = set()
    for member, total in amounts.items():
        parts = [v for m, v in amounts.items() if m != member and 0 < v < total]
        if len(parts) > 14:
            continue
        for size in range(2, len(parts) + 1):
            if any(abs(sum(c) - total) <= 1e-9 * abs(total) for c in combinations(parts, size)):
                found.add(member)
                break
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
    table = Dataset(
        "segments", f"{name}: segments, {period}",
        [
            Column("breakdown", "Breakdown"), Column("member", "Name"),
            Column("subtotal", "Includes other rows", "bool"),
            Column("start", "Start", "date"), Column("end", "End", "date"),
            *(Column(k, label, "money", unit="USD") for k, (label, _) in MEASURES.items()),
        ],
        entity=owner,
    )
    src = table.add_source(origin)
    groups: dict[tuple, dict[str, dict]] = {}
    for (axis, member, start, end), found in members.items():
        groups.setdefault((axis, start, end), {})[member] = {k: v for k, (_, v) in found.items()}
    for (axis, start, end), rows in sorted(
        groups.items(), key=lambda g: (-g[0][2].toordinal(), AXES[g[0][0]])
    ):
        revenue = {m: r["revenue"] for m, r in rows.items() if "revenue" in r}
        sums = _subtotals(revenue)
        for member, figures in sorted(rows.items(), key=lambda r: -r[1].get("revenue", 0)):
            table.add_row(
                f"{AXES[axis]} {_label(xbrl, member)} {end}",
                {"breakdown": AXES[axis], "member": _label(xbrl, member),
                 "subtotal": member in sums, "start": start, "end": end, **figures},
                src=[src],
            )
        whole = totals.get((start, end), {}).get("revenue")
        parts = [(1, v) for m, v in revenue.items() if m not in sums]
        if whole and parts:
            table.check(checking.identity(
                f"{AXES[axis].lower()} revenue adds to the total", f"{AXES[axis]} {end}",
                whole[1], parts))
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
