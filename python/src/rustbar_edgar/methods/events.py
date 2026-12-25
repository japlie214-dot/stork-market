"""What happened: 8-K and 6-K events, earnings releases, offerings, tender
offers and SEC correspondence."""

from __future__ import annotations

import logging
import re
from collections.abc import Callable
from datetime import date
from typing import Any

from rustbar_edgar import cache, filings as provenance
from rustbar_edgar.clean import amendments, headings, names, values
from rustbar_edgar.context import Context
from rustbar_edgar.dataset import Column, Dataset, datasets
from rustbar_edgar.methods import _docs
from rustbar_edgar.methods._facts_data import load
from rustbar_edgar.registry import Param, method

log = logging.getLogger("rustbar_edgar.events")

_COMPANY = Param("company", "company", required=True, description="ticker, CIK or name")


def _limit(default: int, most: int) -> Param:
    return Param("limit", "int", default=default, minimum=1, maximum=most,
                 description="filings, newest first")


_DATES = [Param("start_date", "date"), Param("end_date", "date")]

ITEMS = {
    "1.01": "Entry into a material agreement",
    "1.02": "Termination of a material agreement",
    "1.03": "Bankruptcy or receivership",
    "1.04": "Mine safety",
    "1.05": "Material cybersecurity incident",
    "2.01": "Acquisition or disposal of assets completed",
    "2.02": "Results of operations (earnings)",
    "2.03": "New direct financial obligation",
    "2.04": "Obligation accelerated or increased",
    "2.05": "Exit or restructuring costs",
    "2.06": "Material impairment",
    "3.01": "Delisting or listing-rule notice",
    "3.02": "Unregistered sale of equity",
    "3.03": "Change to holders' rights",
    "4.01": "Change of auditor",
    "4.02": "Earlier financial statements can no longer be relied on",
    "5.01": "Change in control",
    "5.02": "Director or officer change, or pay arrangement",
    "5.03": "Charter or bylaw amendment, or fiscal year change",
    "5.04": "Trading suspension under benefit plans",
    "5.05": "Code of ethics change or waiver",
    "5.06": "Change in shell company status",
    "5.07": "Shareholder vote results",
    "5.08": "Shareholder director nominations",
    "6.01": "ABS informational material",
    "6.02": "Change of servicer or trustee",
    "6.03": "Change in credit enhancement",
    "6.04": "Missed required distribution",
    "6.05": "Securities Act updating disclosure",
    "7.01": "Regulation FD disclosure",
    "8.01": "Other events",
    "9.01": "Financial statements and exhibits",
}


def _items(filing: Any) -> list[str]:
    text = values.clean_text(getattr(filing, "items", None)) or ""
    return [part.strip() for part in text.split(",") if part.strip()]


@method(
    "events",
    title="Events (8-K, 6-K)",
    params=[_COMPANY, *_DATES,
            Param("items", "list", description="8-K items, e.g. 2.02,5.02"), _limit(100, 1000)],
    forms=["8-K", "6-K"],
    cache=cache.LIST,
)
def events(ctx: Context, company: str, start_date: str | None, end_date: str | None,
           items: list[str] | None, limit: int) -> Dataset:
    owner, listed, more = _docs.company_filings(
        ctx, company, ["8-K", "6-K"], limit=limit, start=start_date, end=end_date)
    table = Dataset(
        "events", f"{owner['name']}: events",
        [
            Column("filed", "Filed", "date"), Column("event_date", "Event date", "date"),
            Column("form", "Form"), Column("item", "Item"), Column("event", "What happened"),
            Column("amendment", "Amendment", "bool"), Column("accession", "Accession"),
        ],
        entity=owner,
    )
    wanted = set(items or ())
    for filing in listed:
        found = _items(filing) or [None]
        for item in found:
            if wanted and item not in wanted:
                continue
            what = ITEMS.get(item) if item else None
            if item and what is None:
                what = f"Item {item}"
            if filing.form.startswith("6-K"):
                what = values.clean_text(getattr(filing, "primary_doc_description", None))
            table.add_row(
                f"{filing.accession_no}:{item or 0}",
                {"filed": filing.filing_date,
                 "event_date": getattr(filing, "report_date", None),
                 "form": filing.form, "item": item, "event": what,
                 "amendment": amendments.is_amendment(filing.form),
                 "accession": filing.accession_no},
                src=[table.add_source(provenance.source_of(filing))],
            )
    _docs.note_more(table, more, limit)
    return table


# --- earnings --------------------------------------------------------------


def _is_percent(heading: str | None, shown: list[str], column: int) -> bool:
    """Whether a cell is a percentage. "Change" alone may also head a change in dollars,
    as ExxonMobil's: that one is the difference of two other cells of its row."""
    if "%" in shown[column] or re.search(r"\b(?:pts?|ppts?|points?)\b", shown[column], re.I):
        return True
    if "$" in shown[column]:
        return False
    # The words nearest the figure say it: "% Change", but not "Change - $".
    nearest = (heading or "").rpartition(" - ")[2].lower()
    if "%" in nearest or "percent" in nearest:
        return True
    if "$" in nearest or "amount" in nearest:
        return False
    if re.search(r"%|\bpercent", heading or "", re.I):
        return True
    if "change" not in nearest:
        return False
    number = values.parse_number(shown[column])
    others = [n for i, text in enumerate(shown)
              if i != column and (n := values.parse_number(text.replace("%", ""))) is not None]
    return number is None or not any(
        abs(abs(a - b) - abs(number)) <= 1.5e-9 + 1.01 * (abs(number) >= 100)
        for i, a in enumerate(others) for b in others[i + 1:])


_PER_SHARE = re.compile(r"\bper\b.{0,60}\bshares?\b|\bEPS\b|/share", re.I)

#: Lines that count things in a table of money.
_COUNT = re.compile(
    r"^(?:number of|#)|^(?:(?:total|average|net|new|active|full-time(?: equivalent)?|global|worldwide|paid|desktop"
    r"|online|company-operated|franchised|ending|funded)\s+)*(?:employees|headcount|stores|warehouses|restaurants|hotels"
    r"|rooms|units|customers|subscribers|members|vehicles|deliveries|households|trading days)"
    r"\b(?:\s*[(,].*|\s+(?:at|as of|in operation)\b.*|\s*\d)?$", re.I)
#: Ratios insurers and banks give in percent without its sign.
_RATIO = re.compile(r"\b(?:combined|loss|expense|efficiency|payout|tier 1|capital|overhead|coverage) ratio\b", re.I)
_SHARE_COUNT = re.compile(r"shares? used|(?:weighted|average|diluted|basic).{0,40}\bshares\b(?! ?\()", re.I)


def _release_rows(table: Any, lines: headings.Table, same: dict[int, int]) -> list[list[Any]]:
    """The figures of one table of a release, each under the words that stand over it."""
    from edgar.earnings import _classify_row_type

    # A table with no sign of money, nor a word of its unit, counts things: Realty Income's
    # 188 properties are not 188 millions, whatever the release says of other tables.
    counts = not lines.money and lines.scale is None
    # Cents in a table of whole millions are dollars a share.
    texts = [f.text for _, figures in lines for f in figures if f.number]
    rates = bool(re.match(r"\s*(?:percent(?:age)?|%)\s+change", table.title or "", re.I))
    whole = table.scale.value > 1 and sum("." not in t for t in texts) > len(texts) / 2
    rows = []
    for position, (label, figures) in enumerate(lines):
        label = values.clean_label(label)
        at = same.get(position)
        if at is None:
            kind = _classify_row_type(label or "")
        else:
            kind = table.get_row_type(str(table.dataframe.index[at]), at)
        shown = [f.text for f in figures]
        cells = []
        for column, figure in enumerate(figures):
            if figure.number is None:
                continue
            number, unit = figure.number, kind.name.lower()
            cents = bool(re.search(r"\.\d\d(?!\d)", figure.text))
            if re.search(r"\bbps\b|basis points?", f"{figure.text} {figure.heading or ''}", re.I):
                number, unit = number / 10_000, "percentage"
            elif _is_percent(figure.heading, shown, column) or (rates and "$" not in figure.text):
                number, unit = number / 100, "percentage"
            elif (re.search(r"%|\bpercent", label or "", re.I) or _RATIO.search(label or "")) and abs(number) <= 1000 and "$" not in figure.text:
                number, unit = number / 100, "percentage"
            elif _SHARE_COUNT.search(label or ""):
                unit = "shares"
            elif unit == "percentage":
                # Caterpillar shows the profit and the tax beside the rate they make.
                if abs(number) > 100 or any("%" in text for text in shown):
                    unit = "amount"
                else:
                    number /= 100
            elif _PER_SHARE.search(figure.heading or "") or (cents and whole):
                unit = "per_share"
            elif unit == "per_share" and not cents and (
                    "amount" in (figure.heading or "").lower() or not _PER_SHARE.search(label or "")):
                unit = "amount"
            if unit == "amount" and "$" not in figure.text and (counts or _COUNT.search(label or "")):
                unit = "number"
            if unit == "amount":
                number = round(number * table.scale.value, 4)
            cells.append([figure.heading, number, unit])
        if label and cells:
            rows.append([label, cells])
    return rows


def parse_release(filing: Any) -> dict[str, Any]:
    """The tables of a filing's EX-99 release, amounts scaled to whole units.

    edgartools says which tables hold results, in what units and what kind each line
    is; the figures and the headings over them are read from the cells themselves.
    """
    from edgar.earnings import EarningsRelease

    exhibits = [a for a in filing.attachments
                if str(a.document_type).upper().startswith("EX-99")
                and str(a.document).lower().endswith((".htm", ".html"))]
    if not exhibits:
        return {"document": None, "tables": []}
    exhibits.sort(key=lambda a: str(a.document_type))
    return values.jsonable({"document": exhibits[0].document,
                            "tables": release_tables(EarningsRelease(exhibits[0]), exhibits[0].content)})


def release_tables(release: Any, html: str | bytes | None) -> list[dict[str, Any]]:
    if isinstance(html, bytes):
        html = html.decode("utf-8", "ignore")
    printed = headings.every_table(html) if html and html.strip() else []
    tables: list[dict[str, Any]] = []
    after, taken = 0, set()
    for table in release.financial_tables:
        frame = table.dataframe
        rows = [[n for text in frame.iloc[i] if (n := values.parse_number(str(text).replace("%", "")))
                 is not None] for i in range(len(frame.index))]
        at, same = headings.match(rows, printed, after)
        if at is None or at in taken:
            continue
        after = at
        taken.add(at)
        if found := _release_rows(table, printed[at], same):
            tables.append({"title": values.clean_text(table.title),
                           "statement": table.statement_type.value,
                           "currency": table.currency,
                           "scale": table.scale.value, "rows": found})
    return tables


def _confirmations(ctx: Context, company: str) -> Callable[[str | None, float, str], Any] | None:
    """Finds the filing whose tagged figure for the same period is a release's."""
    try:
        data = load(ctx, company)
    except Exception as exc:
        ctx.check()
        log.info("No tagged figures to hold %s's releases against: %s", company, exc)
        return None
    known: dict[float, list[tuple[date | None, date, date | None]]] = {}
    for units in data.concepts.values():
        for by_period in units.values():
            for (start, end), item in by_period.items():
                for fact in (item.fact, item.first):
                    if isinstance(fact.value, (int, float)):
                        known.setdefault(abs(float(fact.value)), []).append((start, end, fact.filed))

    def find(heading: str | None, value: float, kind: str) -> date | None:
        # A figure of one or two digits is met by chance: only a longer one proves something.
        if kind not in ("amount", "per_share") or len(f"{abs(value):.10g}".replace(".", "").strip("0")) < 3:
            return None
        said = headings.period_of(heading)
        if said is None:
            return None
        end, days = said
        filed = [when for start, last, when in known.get(abs(float(value)), ()) if when
                 and abs((last - end).days) <= 4
                 and (start is None or days is None or abs((last - start).days - days) <= 12)]
        return min(filed, default=None)

    return find


@method(
    "earnings",
    title="Earnings releases",
    params=[_COMPANY, *_DATES, _limit(4, 20)],
    forms=["8-K"],
    cache=cache.LIST,
)
def earnings(ctx: Context, company: str, start_date: str | None, end_date: str | None,
             limit: int) -> dict[str, object]:
    owner, listed, _ = _docs.company_filings(
        ctx, company, ["8-K"], limit=400, start=start_date, end=end_date)
    chosen = [f for f in listed if "2.02" in _items(f)][:limit]
    releases = Dataset(
        "releases", f"{owner['name']}: earnings releases",
        [Column("filed", "Filed", "date"), Column("form", "Form"),
         Column("exhibit", "Exhibit"), Column("tables", "Tables", "int"),
         Column("accession", "Accession")],
        entity=owner,
    )
    figures = Dataset(
        "release_figures", f"{owner['name']}: figures in the releases",
        [
            Column("filed", "Filed", "date"), Column("table", "Table"),
            Column("statement", "Statement"), Column("line", "Line"),
            Column("column", "Column"), Column("amount", "Amount", "money"),
            Column("per_share", "Per share", "per_share"),
            Column("shares", "Shares", "shares"), Column("percent", "Percent", "percent"),
            Column("number", "Number", "float"),
            Column("confirmed", "Confirmed by", "date"),
            Column("currency", "Currency"), Column("accession", "Accession"),
        ],
        entity=owner,
    )
    if not chosen:
        releases.warn("No 8-K with item 2.02 (results of operations) was found.")
    confirmed = _confirmations(ctx, company) if chosen else None
    for filing, doc in _docs.read_each(ctx, chosen, "release-4", parse_release, releases):
        releases.add_row(
            filing.accession_no,
            {"filed": filing.filing_date, "form": filing.form, "exhibit": doc["document"],
             "tables": len(doc["tables"]), "accession": filing.accession_no},
            src=[releases.add_source(provenance.source_of(filing))],
        )
        src = figures.add_source(provenance.source_of(filing))
        for number, table in enumerate(doc["tables"], 1):
            if table["scale"] != 1:
                figures.cleaned("units", 1, "table amounts scaled to whole units")
            for line, (label, cells) in enumerate(table["rows"], 1):
                for column, (heading, value, kind) in enumerate(cells, 1):
                    # A table in millions may count shares in thousands: unknown unit.
                    if kind == "shares" and table["scale"] != 1:
                        figures.cleaned("unknown_unit", 1, "share counts left out")
                        continue
                    name = {"per_share": "per_share", "shares": "shares",
                            "percentage": "percent", "number": "number"}.get(kind, "amount")
                    figures.add_row(
                        f"{filing.accession_no}:{number}:{line}:{column}",
                        {"filed": filing.filing_date,
                         "table": table["title"] or f"Table {number}",
                         "statement": table["statement"], "line": label, "column": heading,
                         "confirmed": confirmed(heading, value, kind) if confirmed else None,
                         name: value, "currency": table["currency"],
                         "accession": filing.accession_no},
                        src=[src],
                    )
    if figures.rows:
        figures.warn("Read from the release's layout, not from tagged data. A figure with a date "
                     "under Confirmed is the same, for the same period, in the report filed then.")
    return datasets(releases=releases, figures=figures)


# --- offerings -------------------------------------------------------------

OFFERING_FORMS = {
    "S-1": "Registration of new securities", "S-3": "Shelf registration",
    "S-4": "Securities for a merger or exchange", "F-1": "Foreign issuer registration",
    "F-3": "Foreign issuer shelf", "424B1": "Prospectus", "424B2": "Prospectus supplement",
    "424B3": "Prospectus supplement", "424B4": "Final prospectus",
    "424B5": "Shelf takedown prospectus", "424B7": "Resale prospectus",
    "FWP": "Free writing prospectus", "EFFECT": "Registration declared effective",
    "1-A": "Regulation A offering statement", "1-K": "Regulation A annual report",
    "253G2": "Regulation A offering circular", "C": "Crowdfunding offering",
    "C-U": "Crowdfunding progress update", "C-AR": "Crowdfunding annual report",
    "D": "Exempt private offering (Regulation D)",
}


def parse_form_d(xml: str) -> dict[str, Any]:
    from edgar.offerings.exempt.formd import FormD

    offering = FormD.from_xml(xml).offering_data
    amounts = offering.offering_sales_amounts
    investors = offering.investors
    return values.jsonable({
        "offered": values.clean_text(amounts.total_offering_amount),
        "sold": values.clean_text(amounts.total_amount_sold),
        "remaining": values.clean_text(amounts.total_remaining),
        "investors": values.parse_int(investors.total_already_invested),
        "non_accredited": investors.has_non_accredited_investors,
        "minimum": values.parse_number(offering.minimum_investment),
        "first_sale": values.parse_date(offering.date_of_first_sale),
        "industry": getattr(offering.industry_group, "industry_group_type", None),
        "exemptions": ", ".join(offering.federal_exemptions or []),
    })


@method(
    "offerings",
    title="Offerings",
    params=[_COMPANY, *_DATES, _limit(100, 500)],
    forms=list(OFFERING_FORMS),
    cache=cache.LIST,
)
def offerings(ctx: Context, company: str, start_date: str | None, end_date: str | None,
              limit: int) -> dict[str, object]:
    owner, listed, more = _docs.company_filings(
        ctx, company, list(OFFERING_FORMS), limit=limit, start=start_date, end=end_date)
    table = Dataset(
        "offerings", f"{owner['name']}: offering filings",
        [Column("filed", "Filed", "date"), Column("form", "Form"),
         Column("meaning", "What it is"), Column("accession", "Accession")],
        entity=owner,
    )
    exempt = Dataset(
        "exempt_offerings", f"{owner['name']}: Form D amounts",
        [
            Column("filed", "Filed", "date"), Column("form", "Form"),
            Column("first_sale", "First sale", "date"),
            Column("offered", "Offering size", "money", unit="USD",
                   description="null when indefinite"),
            Column("sold", "Sold", "money", unit="USD"),
            Column("remaining", "Remaining", "money", unit="USD"),
            Column("indefinite", "Indefinite size", "bool"),
            Column("investors", "Investors", "int"),
            Column("non_accredited", "Non-accredited investors", "bool"),
            Column("minimum", "Minimum investment", "money", unit="USD"),
            Column("industry", "Industry"), Column("exemptions", "Exemptions"),
            Column("accession", "Accession"),
        ],
        entity=owner, currency="USD",
    )
    for filing in listed:
        base = amendments.base_form(filing.form)
        table.add_row(
            filing.accession_no,
            {"filed": filing.filing_date, "form": filing.form,
             "meaning": OFFERING_FORMS.get(base), "accession": filing.accession_no},
            src=[table.add_source(provenance.source_of(filing))],
        )
    private = [f for f in listed if amendments.base_form(f.form) == "D"]
    if len(private) > 20:
        exempt.warn("Only the newest 20 Form D filings were read.")
        private = private[:20]
    for filing, doc in _docs.read_each(
            ctx, private, "formd", lambda f: parse_form_d(_docs.xml_of(f)), exempt):
        indefinite = str(doc["offered"]).casefold() == "indefinite"
        exempt.add_row(
            filing.accession_no,
            {**doc, "offered": None if indefinite else doc["offered"],
             "remaining": None if indefinite else doc["remaining"], "indefinite": indefinite,
             "filed": filing.filing_date, "form": filing.form,
             "accession": filing.accession_no},
            src=[exempt.add_source(provenance.source_of(filing))],
        )
    if exempt.rows:
        exempt.warn("A D/A restates its offering's running totals: do not add rows together.")
    _docs.note_more(table, more, limit)
    return datasets(filings=table, exempt=exempt)


# --- tender offers ---------------------------------------------------------

TENDER_FORMS = {
    "SC TO-T": "Offer by a third party", "SC TO-I": "Company's offer for its own securities",
    "SC TO-C": "Communication before an offer", "SC 14D9": "Target board's recommendation",
    "SC14D9C": "Target's communication before its recommendation",
    "SC 13E3": "Going-private transaction",
}


@method(
    "tender_offers",
    title="Tender offers",
    params=[_COMPANY, _limit(40, 200)],
    forms=list(TENDER_FORMS),
    cache=cache.LIST,
)
def tender_offers(ctx: Context, company: str, limit: int) -> Dataset:
    owner, listed, more = _docs.company_filings(ctx, company, list(TENDER_FORMS), limit=limit)
    table = Dataset(
        "tender_offers", f"{owner['name']}: tender offers",
        [
            Column("filed", "Filed", "date"), Column("form", "Form"),
            Column("role", "What it is"),
            Column("recommendation", "Board says", description="accept, reject or neutral"),
            Column("statement", "Recommendation text"), Column("accession", "Accession"),
        ],
        entity=owner,
    )

    def recommend(filing: Any) -> dict[str, Any]:
        from edgar.tender_offers.schedule14d9 import Schedule14D9

        found = Schedule14D9.from_filing(filing)
        return {"recommendation": found.recommendation, "statement": found.recommendation_text}

    board = [f for f in listed if amendments.base_form(f.form) == "SC 14D9"]
    said = {f.accession_no: doc
            for f, doc in _docs.read_each(ctx, board, "14d9", recommend, table)}
    for filing in listed:
        doc = said.get(filing.accession_no, {})
        table.add_row(
            filing.accession_no,
            {"filed": filing.filing_date, "form": filing.form,
             "role": TENDER_FORMS.get(amendments.base_form(filing.form)),
             "recommendation": doc.get("recommendation"), "statement": doc.get("statement"),
             "accession": filing.accession_no},
            src=[table.add_source(provenance.source_of(filing))],
        )
    _docs.note_more(table, more, limit)
    return table


# --- correspondence --------------------------------------------------------


@method(
    "correspondence",
    title="Letters between the SEC and the company",
    params=[_COMPANY, *_DATES, _limit(100, 500)],
    forms=["UPLOAD", "CORRESP"],
    cache=cache.LIST,
)
def correspondence(ctx: Context, company: str, start_date: str | None, end_date: str | None,
                   limit: int) -> Dataset:
    owner, listed, more = _docs.company_filings(
        ctx, company, ["UPLOAD", "CORRESP"], limit=limit, start=start_date, end=end_date)
    table = Dataset(
        "correspondence", f"{owner['name']}: SEC correspondence",
        [Column("filed", "Released", "date"), Column("letter_date", "Letter date", "date"),
         Column("from", "From"), Column("form", "Form"), Column("accession", "Accession")],
        entity=owner,
    )
    for filing in listed:
        sec = filing.form.upper().startswith("UPLOAD")
        table.add_row(
            filing.accession_no,
            {"filed": filing.filing_date, "letter_date": getattr(filing, "report_date", None),
             "from": "SEC staff" if sec else names.firm_name(owner["name"]),
             "form": filing.form, "accession": filing.accession_no},
            src=[table.add_source(provenance.source_of(filing))],
        )
    if table.rows:
        table.warn("SEC releases these letters weeks or months after they are written; "
                   "read one with filing_document.")
    _docs.note_more(table, more, limit)
    return table
