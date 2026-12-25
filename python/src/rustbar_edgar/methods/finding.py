"""Finding companies and filings, and reading a filing."""

from __future__ import annotations

from collections.abc import Sequence
from datetime import date, timedelta
from typing import Any

from rustbar_edgar import cache, company as companies, filings as provenance
from rustbar_edgar.clean import amendments, names, values
from rustbar_edgar.context import Context
from rustbar_edgar.dataset import Column, Dataset, cursor_offset, datasets
from rustbar_edgar.dataset import document as prose
from rustbar_edgar.errors import bad_request, no_data, not_found, parse_error
from rustbar_edgar.registry import Param, method

_CURSOR = Param("cursor", description="'next' from the previous page")
_ACCESSION = Param("accession", "accession", required=True, description="0000320193-26-000123")
_FTS_WINDOW = 9_900


def _limit(default: int, most: int) -> Param:
    return Param("limit", "int", default=default, minimum=1, maximum=most)


def _describe(form: str) -> str | None:
    from edgar.reference.forms import describe_form

    text = describe_form(amendments.base_form(form), prepend_form=False)
    return None if text.startswith("Form ") else values.clean_text(text)


# --- companies -------------------------------------------------------------


@method(
    "search_companies",
    title="Search companies",
    params=[
        Param("query", required=True, description="ticker, CIK or part of a name"),
        _limit(20, 100),
        Param("all_filers", "bool", default=False, description="also unlisted filers"),
    ],
    cache=cache.DAY,
)
def search_companies(ctx: Context, query: str, limit: int, all_filers: bool) -> Dataset:
    matches = companies.rank(query, companies.listed_companies(), limit)
    if all_filers or not any(m.score >= 80 for m in matches):
        ctx.progress(1, 2, "searching every filer")
        known = {m.listing.cik for m in matches}
        others = companies.search_all_filers(query, limit)
        matches += [m for m in others if m.listing.cik not in known]
        matches.sort(key=lambda m: -m.score)
    table = Dataset(
        "companies",
        f"Companies matching “{query}”",
        [
            Column("cik", "CIK"),
            Column("name", "Name"),
            Column("ticker", "Ticker"),
            Column("tickers", "All tickers"),
            Column("exchange", "Exchange"),
            Column("listed", "Listed", "bool"),
            Column("score", "Match", "int", description="0 to 100"),
        ],
    )
    for match in matches[:limit]:
        found = match.listing
        table.add_row(
            names.cik10(found.cik),
            {
                "cik": names.cik10(found.cik),
                "name": found.name,
                "ticker": next(iter(found.tickers), None),
                "tickers": ", ".join(found.tickers),
                "exchange": next(iter(found.exchanges), None),
                "listed": bool(found.tickers),
                "score": match.score,
            },
        )
    return table


def _address(address: Any) -> str | None:
    if address is None:
        return None
    parts = [
        values.clean_text(getattr(address, name, None))
        for name in ("street1", "street2", "city", "state_or_country_desc", "zipcode")
    ]
    return ", ".join(p for p in parts if p) or None


@method(
    "company",
    title="Company profile",
    params=[Param("company", "company", required=True, description="ticker, CIK or name")],
    cache=cache.LIST,
)
def company_profile(ctx: Context, company: str) -> dict[str, object]:
    found = companies.resolve(company)
    data = found.data
    owner = companies.entity_of(found)
    profile = Dataset(
        "company",
        f"{owner['name']} profile",
        [
            Column("cik", "CIK"),
            Column("name", "Name"),
            Column("tickers", "Tickers"),
            Column("exchanges", "Exchanges"),
            Column("sic", "SIC code"),
            Column("industry", "Industry"),
            Column("category", "Filer category"),
            Column("entity_type", "Entity type"),
            Column("fiscal_year_end", "Fiscal year end", description="month-day"),
            Column("state_of_incorporation", "Incorporated in"),
            Column("ein", "EIN"),
            Column("phone", "Phone"),
            Column("website", "Website", "url"),
            Column("business_address", "Business address"),
            Column("mailing_address", "Mailing address"),
        ],
        entity=owner,
    )
    year_end = values.clean_text(getattr(data, "fiscal_year_end", None))
    if year_end and len(year_end) == 4 and year_end.isdigit():
        year_end = f"{year_end[:2]}-{year_end[2:]}"
    website = values.clean_text(getattr(data, "website", None))
    if website and "://" not in website:
        website = f"https://{website}"
    ein = values.clean_text(getattr(data, "ein", None))
    state = getattr(data, "state_of_incorporation_description", None) or getattr(
        data, "state_of_incorporation", None
    )
    profile.add_row(
        owner["cik"],
        {
            "cik": owner["cik"],
            "name": owner["name"],
            "tickers": ", ".join(owner["tickers"]),
            "exchanges": ", ".join(owner["exchanges"]),
            "sic": getattr(data, "sic", None),
            "industry": getattr(data, "sic_description", None),
            "category": getattr(data, "category", None),
            "entity_type": getattr(data, "entity_type", None),
            "fiscal_year_end": year_end,
            "state_of_incorporation": state,
            "ein": None if ein and set(ein) <= {"0"} else ein,
            "phone": getattr(data, "phone", None),
            "website": website,
            "business_address": _address(getattr(data, "business_address", None)),
            "mailing_address": _address(getattr(data, "mailing_address", None)),
        },
    )
    former = Dataset(
        "former_names",
        f"{owner['name']}: former names",
        [Column("name", "Name"), Column("from", "From", "date"), Column("to", "To", "date")],
        entity=owner,
    )
    for item in getattr(data, "former_names", None) or []:
        former.add_row(
            item.get("name"),
            {
                "name": names.firm_name(item.get("name")),
                "from": item.get("from"),
                "to": item.get("to"),
            },
        )
    return datasets(profile=profile, former_names=former)


# --- filing lists ----------------------------------------------------------


def _day(text: str | None) -> date | None:
    return values.to_date(text)


def _between(table: Any, column: str, start: str | None, end: str | None) -> Any:
    import pyarrow as pa
    import pyarrow.compute as pc

    if start:
        table = table.filter(pc.greater_equal(table[column], pa.scalar(_day(start), pa.date32())))
    if end:
        table = table.filter(pc.less_equal(table[column], pa.scalar(_day(end), pa.date32())))
    return table


def _originals(table: Any) -> Any:
    import pyarrow.compute as pc

    return table.filter(pc.invert(pc.ends_with(table["form"], "/A")))


def _filing_list(title: str, owner: dict[str, object] | None) -> Dataset:
    return Dataset(
        "filings",
        title,
        [
            Column("accession", "Accession"),
            Column("form", "Form"),
            Column("filed", "Filed", "date"),
            Column("period", "Period", "date"),
            Column("accepted", "Accepted", "datetime"),
            Column("cik", "CIK"),
            Column("company", "Company"),
            Column("description", "Description"),
            Column("items", "Items"),
            Column("size", "Size", "int", unit="bytes"),
            Column("xbrl", "XBRL", "bool"),
            Column("url", "Index", "url"),
            Column("document_url", "Document", "url"),
        ],
        entity=owner,
    )


def _add_filings(table: Dataset, rows: Sequence[dict[str, Any]], cik: Any, name: Any) -> None:
    for row in rows:
        accession = row["accession_number"]
        filer = row.get("cik") or cik
        url = provenance.filing_url(filer, accession)
        primary = values.clean_text(row.get("primaryDocument"))
        primary_url = f"{url.rsplit('/', 1)[0]}/{primary}" if url and primary else None
        src = table.source(accession, row["form"], row["filing_date"], row.get("reportDate"), url)
        items = values.clean_text(row.get("items"))
        table.add_row(
            accession if filer == cik or cik else f"{accession}:{filer}",
            {
                "accession": accession,
                "form": row["form"],
                "filed": row["filing_date"],
                "period": row.get("reportDate"),
                "accepted": row.get("acceptanceDateTime"),
                "cik": names.cik10(filer),
                "company": names.firm_name(row.get("company") or name),
                "description": _describe(row["form"]),
                "items": items.replace(",", ", ") if items else None,
                "size": row.get("size"),
                "xbrl": row.get("isXBRL"),
                "url": url,
                "document_url": primary_url,
            },
            src=[src],
        )


def _company_filings(
    found: Any,
    form: list[str] | None,
    start: str | None,
    end: str | None,
    originals_only: bool,
    needed: int,
) -> Any:
    """The company's filings as an Arrow table, newest first.

    Only the recent page SEC sends first is read when it already holds more
    than the ``needed`` rows: older filings cannot sort above them.
    """
    for full in (False, True):
        listed = found.get_filings(
            form=form or None, amendments=not originals_only, trigger_full_load=full
        )
        if listed is None:
            return None
        table = _between(listed.data, "filing_date", start, end)
        if originals_only and table.num_rows:
            table = _originals(table)
        if table.num_rows > needed:
            break
    return table


@method(
    "filings",
    title="Filings",
    params=[
        Param("company", "company", description="ticker, CIK or name; all filers when absent"),
        Param("form", "list", description="form types, e.g. 10-K,10-Q"),
        Param("start_date", "date", description="filed on or after"),
        Param("end_date", "date", description="filed on or before"),
        Param("amendments", "bool", default=True),
        _CURSOR,
        _limit(100, 1000),
    ],
    cache=cache.LIST,
)
def filings(
    ctx: Context,
    company: str | None,
    form: list[str] | None,
    start_date: str | None,
    end_date: str | None,
    amendments: bool,
    cursor: str | None,
    limit: int,
) -> Dataset:
    if start_date and end_date and start_date > end_date:
        raise bad_request("start_date is after end_date")
    offset = cursor_offset(cursor)
    forms = [f.upper() for f in form] if form else None

    if company:
        found = companies.resolve(company)
        owner = companies.entity_of(found)
        ctx.check()
        rows = _company_filings(found, forms, start_date, end_date, not amendments, offset + limit)
        table = _filing_list(f"{owner['name']} filings", owner)
        cik, name = found.cik, found.name
    else:
        rows = _index_filings(forms, start_date, end_date, amendments)
        table = _filing_list("Filings", None)
        cik = name = None
    total = 0 if rows is None else rows.num_rows
    if total:
        _add_filings(table, rows.slice(offset, limit).to_pylist(), cik, name)
    table.next = str(offset + limit) if offset + limit < total else None
    return table


def _index_filings(
    form: list[str] | None, start: str | None, end: str | None, with_amendments: bool
) -> Any:
    """Every filer's filings, from SEC's quarterly indexes."""
    from edgar import get_filings

    period = None
    if start or end:
        last = _day(end) or date.today()
        first = _day(start) or last - timedelta(days=90)
        if (last - first).days > 731:
            raise bad_request("name a company, or ask for two years at most")
        period = f"{first.isoformat()}:{last.isoformat()}"
    listed = get_filings(form=form or None, filing_date=period, amendments=with_amendments)
    if listed is None:
        return None
    table = listed.data
    if not with_amendments and table.num_rows:
        table = _originals(table)
    return table


@method(
    "current_filings",
    title="Just filed",
    params=[
        Param("form", "str", description="one form type"),
        Param("owner", default="include", choices=("include", "exclude", "only"),
              description="insider ownership filings"),
        _CURSOR,
    ],
    cache=cache.LIVE,
)
def current_filings(ctx: Context, form: str | None, owner: str, cursor: str | None) -> Dataset:
    from edgar.current_filings import get_current_entries_on_page

    offset = cursor_offset(cursor)
    wanted = form.upper() if form else None
    entries = get_current_entries_on_page(count=100, start=offset, form=wanted, owner=owner)

    table = Dataset(
        "current_filings",
        f"Just filed: {wanted}" if wanted else "Just filed",
        [
            Column("accession", "Accession"),
            Column("form", "Form"),
            Column("company", "Company"),
            Column("cik", "CIK"),
            Column("filers", "Also filed for"),
            Column("filed", "Filed", "date"),
            Column("accepted", "Accepted", "datetime"),
            Column("url", "Index", "url"),
        ],
    )
    # The feed lists a filing once for each party to it (issuer, owner, ...).
    grouped: dict[str, list[dict[str, Any]]] = {}
    for entry in entries:
        # SEC's type filter also matches by prefix ("4" returns 424B5).
        if wanted and entry["form"].upper() not in (wanted, f"{wanted}/A"):
            continue
        grouped.setdefault(entry["accession_number"], []).append(entry)
    for accession, parties in grouped.items():
        first = parties[0]
        url = provenance.filing_url(first["cik"], accession)
        src = table.source(accession, first["form"], first["filing_date"], None, url)
        others = dict.fromkeys(names.firm_name(p["company"]) for p in parties[1:])
        table.cleaned("dedupe", len(parties) - 1, "one row per filing")
        table.add_row(
            accession,
            {
                "accession": accession,
                "form": first["form"],
                "company": names.firm_name(first["company"]),
                "cik": names.cik10(first["cik"]),
                "filers": "; ".join(o for o in others if o),
                "filed": first["filing_date"],
                "accepted": first["accepted"],
                "url": url,
            },
            src=[src],
        )
    table.next = str(offset + len(entries)) if len(entries) == 100 else None
    return table


@method(
    "full_text_search",
    title="Full-text search",
    params=[
        Param("query", description='words or an "exact phrase"'),
        Param("form", "list", description="form types"),
        Param("items", "list", description="8-K items, e.g. 1.05"),
        Param("company", "company", description="only this filer"),
        Param("start_date", "date"),
        Param("end_date", "date"),
        _CURSOR,
        _limit(50, 100),
    ],
    cache=cache.LIST,
)
def full_text_search(
    ctx: Context,
    query: str | None,
    form: list[str] | None,
    items: list[str] | None,
    company: str | None,
    start_date: str | None,
    end_date: str | None,
    cursor: str | None,
    limit: int,
) -> Dataset:
    # search_filings cannot start part-way; its page fetcher can (edgartools is pinned).
    from edgar.search.efts import EFTS_EARLIEST_DATE, _efts_forms, _fetch_page

    if not query and not items:
        raise bad_request("full_text_search needs a query or items")
    offset = cursor_offset(cursor)
    if offset > _FTS_WINDOW:
        raise bad_request("SEC serves only the first 10,000 matches")
    request: dict[str, str] = {"q": query or ""}
    if form:
        request["forms"] = ",".join(_efts_forms([f.upper() for f in form]))
    if items:
        request["items"] = ",".join(items)
    if start_date or end_date:
        # SEC ignores the range unless both ends are given.
        request["dateRange"] = "custom"
        request["startdt"] = start_date or EFTS_EARLIEST_DATE
        request["enddt"] = end_date or (date.today() + timedelta(days=1)).isoformat()
    owner = None
    if company:
        found = companies.resolve(company)
        owner = companies.entity_of(found)
        request["ciks"] = owner["cik"]
    ctx.check()
    hits, total, _ = _fetch_page(request, offset=offset, limit=limit)

    table = Dataset(
        "full_text_search",
        f"Filings mentioning {query}" if query else f"8-K items {', '.join(items or [])}",
        [
            Column("accession", "Accession"),
            Column("form", "Form"),
            Column("filed", "Filed", "date"),
            Column("period", "Period", "date"),
            Column("company", "Company"),
            Column("cik", "CIK"),
            Column("document", "Document"),
            Column("document_type", "Document type"),
            Column("description", "Description"),
            Column("items", "Items"),
            Column("location", "Location"),
            Column("documents", "Matching documents", "int"),
            Column("score", "Score", "float"),
            Column("url", "Link", "url"),
        ],
        entity=owner,
    )
    grouped: dict[str, list[Any]] = {}
    for hit in hits:
        grouped.setdefault(hit.accession_number, []).append(hit)
    for accession, matches in grouped.items():
        best = max(matches, key=lambda h: h.score)
        url = provenance.filing_url(best.cik, accession)
        link = url
        if url and best.document_id:
            link = f"{url.rsplit('/', 1)[0]}/{best.document_id}"
        src = table.source(accession, best.form, best.filed, best.period, url)
        table.cleaned("dedupe", len(matches) - 1, "one row per filing")
        table.add_row(
            accession,
            {
                "accession": accession,
                "form": best.form,
                "filed": best.filed,
                "period": best.period,
                "company": names.firm_name(best.company),
                "cik": names.cik10(best.cik),
                "document": best.document_id,
                "document_type": best.file_type,
                "description": best.file_description,
                "items": ", ".join(best.items),
                "location": best.location,
                "documents": len(matches),
                "score": round(best.score, 2),
                "url": link,
            },
            src=[src],
        )
    following = offset + len(hits)
    more = hits and following < total and following <= _FTS_WINDOW
    table.next = str(following) if more else None
    if total >= 10_000:
        table.warn("10,000 or more matches; narrow the search to see the rest.")
    return table


# --- one filing ------------------------------------------------------------


def _index_page(filing: Any) -> Any:
    """The filing's index page on SEC, which lists its documents."""
    found = filing.homepage
    if not found.attachments.documents:
        filing._filing_homepage = None  # fetch it again next time
        raise parse_error(f"SEC's index page for {filing.accession_no} lists no documents")
    return found


def _attachment_table(filing: Any, title: str) -> Dataset:
    table = Dataset(
        "attachments",
        title,
        [
            Column("sequence", "Seq", "int"),
            Column("document", "File"),
            Column("type", "Type"),
            Column("description", "Description"),
            Column("size", "Size", "int", unit="bytes"),
            Column("data", "Data file", "bool"),
            Column("exhibit", "Exhibit", "bool"),
            Column("url", "Link", "url"),
        ],
    )
    src = table.add_source(provenance.source_of(filing))
    listed = _index_page(filing).attachments
    for is_data, group in ((False, listed.documents), (True, listed.data_files)):
        for item in group or []:
            kind = values.clean_text(item.document_type)
            table.add_row(
                item.document or item.sequence_number,
                {
                    "sequence": item.sequence_number,
                    "document": item.document,
                    "type": kind,
                    "description": item.display_description,
                    "size": item.size,
                    "data": is_data,
                    "exhibit": bool(kind and kind.upper().startswith("EX-")),
                    "url": item.url,
                },
                src=[src],
            )
    return table


@method("attachments", title="Documents and exhibits", params=[_ACCESSION], cache=cache.FOREVER)
def attachments(ctx: Context, accession: str) -> Dataset:
    filing = provenance.get_filing(accession)
    ctx.check()
    return _attachment_table(filing, f"{filing.form} {accession}: documents")


@method("filing", title="Filing", params=[_ACCESSION], cache=cache.FOREVER)
def filing_detail(ctx: Context, accession: str) -> dict[str, object]:
    filing = provenance.get_filing(accession)
    ctx.check()
    index = _index_page(filing)
    dates = index.get_filing_dates() or (None, None, None)
    filed, accepted, period = dates
    origin = provenance.source_of(filing)
    origin["period"] = values.parse_date(period)
    company_name = names.firm_name(filing.company)
    title = f"{filing.form}: {company_name}"

    detail = Dataset(
        "filing",
        title,
        [
            Column("accession", "Accession"),
            Column("form", "Form"),
            Column("description", "Meaning"),
            Column("company", "Company"),
            Column("cik", "CIK"),
            Column("filed", "Filed", "date"),
            Column("accepted", "Accepted", "datetime", description="US Eastern time"),
            Column("period", "Period", "date"),
            Column("data_object", "Parsed as"),
            Column("url", "Index", "url"),
            Column("document_url", "Document", "url"),
        ],
    )
    primary = index.primary_html_document or index.primary_xml_document
    detail.add_row(
        accession,
        {
            "accession": accession,
            "form": filing.form,
            "description": _describe(filing.form),
            "company": company_name,
            "cik": names.cik10(filing.cik),
            "filed": filed or filing.filing_date,
            "accepted": accepted,
            "period": period,
            "data_object": filing.obj_type,
            "url": origin["url"],
            "document_url": primary.url if primary else None,
        },
        src=[detail.add_source(origin)],
    )

    filers = Dataset(
        "filers", f"{title}: parties", [Column("cik", "CIK"), Column("name", "Name")]
    )
    src = filers.add_source(origin)
    for party in index.get_filers():
        cik = names.cik10(party.cik)
        filers.add_row(
            cik or party.company_name,
            {"cik": cik, "name": names.firm_name(party.company_name)},
            src=[src],
        )
    return datasets(filing=detail, filers=filers)


_WHOLE = "full"


def _matching_attachment(filing: Any, wanted: str) -> Any:
    for item in filing.attachments:
        if wanted.casefold() in (str(item.document).casefold(), str(item.sequence_number)):
            return item
    raise not_found(f"the filing has no document {wanted!r}")


def _attachment_markdown(item: Any) -> str:
    if item.is_binary():
        raise no_data(f"{item.document} is not a text document; open {item.url}")
    text = item.markdown() if item.is_html() else None
    if text is None:
        content = item.content
        text = content if isinstance(content, str) else None
    return values.clean_markdown(text)


def _primary_sections(filing: Any, wanted: str | None) -> list[tuple[str, str, str]]:
    parsed = filing.parse()
    if parsed is None:
        # Plain-text filings from before 2002 have no structure to find.
        return [("document", filing.form, values.clean_markdown(filing.text()))]
    if wanted != _WHOLE:
        found = []
        for name, section in parsed.sections.items():
            if wanted and name.casefold() != wanted.casefold():
                continue
            text = values.clean_markdown(section.markdown())
            if text:
                found.append((name, section.title, text))
        if found:
            return found
        if wanted:
            raise not_found(f"the document has no section {wanted!r}")
    return [("document", filing.form, values.clean_markdown(parsed.to_markdown()))]


@method(
    "filing_document",
    title="Read a filing",
    params=[
        _ACCESSION,
        Param("document", description="an exhibit's file name or sequence number"),
        Param("section", description="one section id, or 'full' for the whole text"),
    ],
    cache=cache.FOREVER,
)
def filing_document(
    ctx: Context, accession: str, document: str | None, section: str | None
) -> dict[str, object]:
    filing = provenance.get_filing(accession)
    ctx.progress(1, 3, "downloading")
    company_name = names.firm_name(filing.company)
    if document:
        item = _matching_attachment(filing, document)
        ctx.progress(2, 3, "reading")
        heading = item.display_description or item.document
        sections = [(item.document, heading, _attachment_markdown(item))]
        title = f"{company_name} {filing.form}: {heading}"
    else:
        ctx.progress(2, 3, "reading")
        sections = _primary_sections(filing, section)
        title = f"{company_name} {filing.form}"
    if not any(text for _, _, text in sections):
        raise no_data(f"{accession} has no readable text")
    return prose(title, sections, provenance.source_of(filing))
