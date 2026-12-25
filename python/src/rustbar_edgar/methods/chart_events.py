"""What happened to a company, by day, for marking on a price chart."""

from __future__ import annotations

from rustbar_edgar import cache, company as companies, filings as provenance
from rustbar_edgar.clean import amendments, values
from rustbar_edgar.context import Context
from rustbar_edgar.dataset import Column, Dataset
from rustbar_edgar.errors import bad_request, no_data
from rustbar_edgar.methods._facts_data import load
from rustbar_edgar.registry import Param, method

KINDS = ("earnings", "report", "event", "insider", "split")
_REPORTS = ("10-K", "10-Q", "20-F", "40-F", "10-KT", "10-QT")
_INSIDER = ("3", "4", "5", "144")


def kind_of(form: str, items: str) -> str | None:
    base = amendments.base_form(form)
    if base in _REPORTS:
        return "report"
    if base == "8-K":
        return "earnings" if "2.02" in items else "event"
    if base == "6-K":
        return "event"
    return "insider" if base in _INSIDER else None


@method(
    "chart_events",
    title="Events by day",
    params=[
        Param("company", "company", required=True, description="ticker, CIK or name"),
        Param("kinds", "list", description=",".join(KINDS)),
        Param("start_date", "date"),
        Param("end_date", "date"),
    ],
    cache=cache.LIST,
)
def chart_events(
    ctx: Context, company: str, kinds: list[str] | None,
    start_date: str | None, end_date: str | None,
) -> Dataset:
    wanted = {k.casefold() for k in kinds or KINDS}
    if wanted - set(KINDS):
        raise bad_request(f"kinds: {', '.join(KINDS)}")
    found = companies.resolve(company)
    owner = companies.entity_of(found)
    # The page SEC sends first holds the latest thousand filings or a year of them.
    listed = found.get_filings(trigger_full_load=False)
    rows = [] if listed is None else listed.data.to_pylist()
    oldest = min((values.parse_date(r["filing_date"]) for r in rows), default=None)
    if start_date and (oldest is None or start_date < oldest):
        listed = found.get_filings(trigger_full_load=True)
        rows = [] if listed is None else listed.data.to_pylist()
        oldest = min((values.parse_date(r["filing_date"]) for r in rows), default=None)
    ctx.check()

    table = Dataset(
        "chart_events", f"{owner['name']}: events",
        [
            Column("date", "Date", "date"),
            Column("time", "Accepted", "datetime", description="as SEC stamps it"),
            Column("kind", "Kind"), Column("label", "Event"), Column("ratio", "Split ratio", "float"),
            Column("items", "8-K items"), Column("accession", "Accession"), Column("url", "Link", "url"),
        ],
        entity=owner,
    )
    events: list[tuple[str, dict, int | None]] = []
    for row in rows:
        items = values.clean_text(row.get("items")) or ""
        kind = kind_of(row["form"], items)
        day = values.parse_date(row["filing_date"])
        if kind not in wanted or day is None:
            continue
        url = provenance.filing_url(row.get("cik") or found.cik, row["accession_number"])
        label = {
            "earnings": "Results announced", "report": f"{row['form']} filed",
            "event": f"{row['form']} filed", "insider": f"Insider form {row['form']}",
        }[kind]
        events.append((day, {
            "date": day, "time": row.get("acceptanceDateTime"), "kind": kind, "label": label,
            "items": items.replace(",", ", ") or None,
            "accession": row["accession_number"], "url": url,
        }, table.source(row["accession_number"], row["form"], day, row.get("reportDate"), url)))
    if "split" in wanted:
        try:
            splits = load(ctx, company).splits
        except Exception as exc:  # no XBRL facts: the filings still stand
            table.warn(f"Splits are not known: {exc}")
            splits = []
        for split in splits:
            ratio = split.ratio
            text = f"{ratio:g}-for-1" if ratio >= 1 else f"1-for-{1 / ratio:g}"
            events.append((split.date.isoformat(), {
                "date": split.date, "kind": "split", "label": f"Stock split {text}", "ratio": ratio,
            }, None))
        if splits:
            table.warn("A split's date is when filings first show it, not the day it took effect.")
    for day, row, src in sorted(events, key=lambda e: e[0], reverse=True):
        if (start_date and day < start_date) or (end_date and day > end_date):
            continue
        table.add_row(
            row.get("accession") or f"split {day}", row, src=[] if src is None else [src]
        )
    if not table.rows:
        raise no_data(f"no such events for {owner['name']}")
    if oldest and (not start_date or start_date < oldest):
        table.warn(f"Filings before {oldest} are read when start_date asks for them.")
    return table
