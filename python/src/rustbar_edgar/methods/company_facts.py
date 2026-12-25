"""One company's XBRL facts, one concept of it, and one concept across all companies."""

from __future__ import annotations

from rustbar_edgar import cache
from rustbar_edgar.clean import names
from rustbar_edgar.context import Context
from rustbar_edgar.dataset import Column, Dataset, cursor_offset
from rustbar_edgar.errors import bad_request, no_data
from rustbar_edgar.filings import filing_url
from rustbar_edgar.methods._facts_data import CompanyData, load
from rustbar_edgar.registry import Param, method

_TAXONOMIES = ("us-gaap", "ifrs-full", "dei", "srt", "invest")
_PERIOD = r"CY\d{4}(Q[1-4]I?)?"


def _full_names(data: CompanyData, text: str) -> list[str]:
    """The company's concepts a user's ``Revenues`` or ``us-gaap:Revenues`` names."""
    wanted = text.casefold()
    return [c for c in data.concepts
            if wanted in (c.casefold(), c.partition(":")[2].casefold())]


def _fact_table(data: CompanyData, title: str, dataset: str) -> Dataset:
    return Dataset(
        dataset, title,
        [
            Column("concept", "Concept"), Column("label", "Label"), Column("unit", "Unit"),
            Column("period", "Fiscal period"),
            Column("start", "Start", "date"), Column("end", "End", "date"),
            Column("value", "Value", "float"),
            Column("first_reported", "First reported", "float"),
            Column("filed", "Filed", "date"), Column("form", "Form"),
            Column("accession", "Accession"),
        ],
        entity=data.entity,
    )


def _facts_of(data: CompanyData, concepts: list[str]) -> list[tuple]:
    found = []
    for concept in concepts:
        for unit, periods in data.concepts[concept].items():
            for (start, end), item in periods.items():
                found.append((end, start, concept, unit, item))
    found.sort(key=lambda f: (f[2], f[3]))
    found.sort(key=lambda f: (f[0], f[1] or f[0]), reverse=True)
    return found


def _add(table: Dataset, data: CompanyData, found: list[tuple]) -> None:
    for end, start, concept, unit, item in found:
        if not isinstance(item.value, (int, float)):
            continue
        fact = item.fact
        src = data.source(table, fact.accession)
        table.add_row(
            f"{concept} {unit} {start or ''}..{end}",
            {
                "concept": concept, "label": data.labels.get(concept), "unit": unit,
                "period": data.calendar.label(start, end).key, "start": start, "end": end,
                "value": item.value, "first_reported": item.first.value,
                "filed": fact.filed, "form": fact.form, "accession": fact.accession,
            },
            src=[] if src is None else [src],
            flags={"value": item.flags} if item.flags else None,
        )
    table.cleaned("dedupe", data.collapsed, "repeated facts of the company collapsed to one")
    table.cleaned("restated", sum(f[4].restated for f in found), "facts a later filing changed")


@method(
    "facts",
    title="XBRL facts",
    params=[
        Param("company", "company", required=True, description="ticker, CIK or name"),
        Param("search", description="part of a concept name or label"),
        Param("form", description="only facts whose latest filing is of this form"),
        Param("start_date", "date", description="periods ending on or after"),
        Param("cursor"),
        Param("limit", "int", default=200, minimum=1, maximum=2000),
    ],
    cache=cache.LIST,
)
def facts(
    ctx: Context, company: str, search: str | None, form: str | None,
    start_date: str | None, cursor: str | None, limit: int,
) -> Dataset:
    offset = cursor_offset(cursor)
    data = load(ctx, company)
    concepts = list(data.concepts)
    if search:
        wanted = search.casefold()
        concepts = [c for c in concepts
                    if wanted in c.casefold() or wanted in data.labels.get(c, "").casefold()]
    found = _facts_of(data, concepts)
    if form:
        found = [f for f in found if f[4].fact.form.upper() == form.upper()]
    if start_date:
        found = [f for f in found if f[0].isoformat() >= start_date]
    if not found:
        raise no_data(f"no facts of {data.entity['name']} match")
    table = _fact_table(data, f"{data.entity['name']}: XBRL facts", "facts")
    _add(table, data, found[offset:offset + limit])
    table.next = str(offset + limit) if offset + limit < len(found) else None
    return table


@method(
    "concept",
    title="One XBRL concept",
    params=[
        Param("company", "company", required=True, description="ticker, CIK or name"),
        Param("concept", required=True, description="Revenues or us-gaap:Revenues"),
        Param("cursor"),
        Param("limit", "int", default=200, minimum=1, maximum=2000),
    ],
    cache=cache.LIST,
)
def concept_history(
    ctx: Context, company: str, concept: str, cursor: str | None, limit: int
) -> Dataset:
    offset = cursor_offset(cursor)
    data = load(ctx, company)
    matching = _full_names(data, concept)
    if not matching:
        raise no_data(f"{data.entity['name']} reports no concept {concept!r}")
    found = _facts_of(data, matching)
    table = _fact_table(data, f"{data.entity['name']}: {', '.join(matching)}", "concept")
    _add(table, data, found[offset:offset + limit])
    table.next = str(offset + limit) if offset + limit < len(found) else None
    return table


@method(
    "frames",
    title="One concept, all companies",
    params=[
        Param("concept", required=True, description="Revenues, Assets, ..."),
        Param("period", required=True,
              description="CY2025 (year), CY2025Q1 (quarter), CY2025Q4I (balance)"),
        Param("unit", description="USD, shares, USD-per-shares, pure; by the concept if omitted"),
        Param("taxonomy", default="us-gaap", choices=_TAXONOMIES),
        Param("cursor"),
        Param("limit", "int", default=100, minimum=1, maximum=5000),
    ],
    cache=cache.DAY,
)
def frames(
    ctx: Context, concept: str, period: str, unit: str | None, taxonomy: str,
    cursor: str | None, limit: int,
) -> Dataset:
    import re

    from edgar.exceptions import TransportError, http_status
    from edgar.httprequests import download_json

    offset = cursor_offset(cursor)
    frame = period.upper()
    if not re.fullmatch(_PERIOD, frame):
        raise bad_request("period: CY2025, CY2025Q1 or CY2025Q4I")
    concept = concept.rpartition(":")[2]
    if not unit:
        unit = ("USD-per-shares" if "PerShare" in concept or "PerDilutedShare" in concept
                else "shares" if re.search("SharesOutstanding|NumberOf.*Shares", concept)
                else "USD")
    unit = unit.replace("/", "-per-")
    if not re.fullmatch(r"[A-Za-z][A-Za-z0-9]*", concept) or not re.fullmatch(r"[A-Za-z-]+", unit):
        raise bad_request("concept or unit: letters only")
    address = f"https://data.sec.gov/api/xbrl/frames/{taxonomy}/{concept}/{unit}/{frame}.json"
    import httpx2

    try:
        answer = download_json(address)
    except (httpx2.HTTPStatusError, TransportError) as exc:
        if http_status(exc) == 404:
            raise no_data(f"SEC has no {concept} in {unit} for {frame}") from None
        raise
    ctx.check()
    listed = sorted(answer.get("data") or [], key=lambda r: r.get("val") or 0, reverse=True)
    if not listed:
        raise no_data(f"SEC has no {concept} in {unit} for {frame}")
    table = Dataset(
        "frames", f"{answer.get('label') or concept}, {frame}",
        [
            Column("rank", "Rank", "int"), Column("cik", "CIK"), Column("company", "Company"),
            Column("location", "Location"), Column("start", "Start", "date"),
            Column("end", "End", "date"), Column("value", "Value", "float", unit=unit),
            Column("accession", "Accession"),
        ],
    )
    for rank, row in enumerate(listed[offset:offset + limit], offset + 1):
        url = filing_url(row.get("cik"), row.get("accn"))
        src = table.source(row.get("accn"), None, None, row.get("end"), url)
        cik = names.cik10(row.get("cik"))
        table.add_row(
            cik,
            {
                "rank": rank, "cik": cik, "company": names.firm_name(row.get("entityName")),
                "location": row.get("loc"), "start": row.get("start"), "end": row.get("end"),
                "value": row.get("val"), "accession": row.get("accn"),
            },
            src=[src],
        )
    table.next = str(offset + limit) if offset + limit < len(listed) else None
    table.warn("SEC's frames take the fact nearest the calendar period from each filer, as "
               "filed: period lengths differ and filing errors are not corrected.")
    return table
