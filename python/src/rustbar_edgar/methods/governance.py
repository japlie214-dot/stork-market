"""The proxy statement (pay, pay against performance, votes) and the auditor."""

from __future__ import annotations

from typing import Any

from rustbar_edgar import cache, filings as provenance
from rustbar_edgar.clean import values
from rustbar_edgar.context import Context
from rustbar_edgar.dataset import Column, Dataset, datasets
from rustbar_edgar.errors import no_data
from rustbar_edgar.methods import _docs
from rustbar_edgar.registry import Param, method

_COMPANY = Param("company", "company", required=True, description="ticker, CIK or name")

PAY = (
    ("ceo_total", "ecd:PeoTotalCompAmt", "CEO total (pay table)", "money"),
    ("ceo_actually_paid", "ecd:PeoActuallyPaidCompAmt", "CEO actually paid", "money"),
    ("others_total", "ecd:NonPeoNeoAvgTotalCompAmt", "Other officers, average total", "money"),
    ("others_actually_paid", "ecd:NonPeoNeoAvgCompActuallyPaidAmt",
     "Other officers, average actually paid", "money"),
    ("tsr", "ecd:TotalShareholderRtnAmt", "Value of $100 invested", "money"),
    ("peer_tsr", "ecd:PeerGroupTotalShareholderRtnAmt", "Peers: value of $100", "money"),
    ("net_income", "us-gaap:NetIncomeLoss", "Net income", "money"),
    ("selected_measure", "ecd:CoSelectedMeasureAmt", "Company-selected measure", "float"),
)


def _facts(xbrl: Any, concept: str) -> list[dict[str, Any]]:
    """The consolidated (no dimension) facts of a concept, with their periods."""
    frame = xbrl.facts.to_dataframe()
    if frame is None or not len(frame):
        return []
    found = frame[frame["concept"] == concept]
    dimensions = [c for c in found.columns if c.startswith("dim_")]
    if dimensions:
        found = found[found[dimensions].isna().all(axis=1)]
    return found.to_dict("records")


def parse_proxy(filing: Any) -> dict[str, Any]:
    from edgar.proxy.html_extractor import extract_voting_proposals

    xbrl = filing.xbrl()
    years: dict[str, dict[str, Any]] = {}
    ceo: list[str] = []
    measure = None
    if xbrl is not None:
        for key, concept, _, _ in PAY:
            for fact in _facts(xbrl, concept):
                end = values.parse_date(fact.get("period_end"))
                number = values.parse_number(fact.get("numeric_value"))
                if end and number is not None:
                    years.setdefault(end, {}).setdefault(key, number)
        ceo = [t for t in (values.clean_text(f.get("value")) for f in _facts(xbrl, "ecd:PeoName")) if t]
        for fact in _facts(xbrl, "ecd:CoSelectedMeasureName"):
            measure = values.clean_text(fact.get("value")) or measure
    proposals = [
        {"number": p.number, "proposal": p.description, "board": p.board_recommendation,
         "kind": p.proposal_type}
        for p in extract_voting_proposals(filing.text() or "")
    ]
    return values.jsonable({"years": years, "ceo": "; ".join(dict.fromkeys(ceo)) or None,
                            "measure": measure, "proposals": proposals})


@method(
    "proxy",
    title="Proxy statement",
    params=[_COMPANY],
    forms=["DEF 14A"],
    cache=cache.LIST,
)
def proxy(ctx: Context, company: str) -> dict[str, object]:
    owner, listed, _ = _docs.company_filings(ctx, company, ["DEF 14A"], limit=3)
    listed = [f for f in listed if f.form.upper().startswith("DEF 14A")]
    if not listed:
        raise no_data(f"{owner['name']} has filed no DEF 14A proxy statement")
    pay = Dataset(
        "pay_vs_performance", f"{owner['name']}: pay against performance",
        [Column("year_end", "Fiscal year end", "date"),
         *(Column(k, label, kind, unit="USD" if kind == "money" else None)
           for k, _, label, kind in PAY),
         Column("ceo", "CEO"), Column("measure", "Selected measure")],
        entity=owner, currency="USD",
    )
    votes = Dataset(
        "proposals", f"{owner['name']}: proposals to be voted on",
        [Column("number", "No.", "int"), Column("proposal", "Proposal"),
         Column("board", "Board recommends"), Column("kind", "Kind")],
        entity=owner,
    )
    for filing, doc in _docs.read_each(ctx, listed[:1], "proxy", parse_proxy, pay):
        src = pay.add_source(provenance.source_of(filing))
        for end in sorted(doc["years"], reverse=True):
            figures = doc["years"][end]
            if not any(k.startswith(("ceo", "others", "tsr")) for k in figures):
                continue
            pay.add_row(end, {**figures, "year_end": end, "ceo": doc["ceo"],
                              "measure": doc["measure"]}, src=[src])
        for item in doc["proposals"]:
            votes.add_row(item["number"], item,
                          src=[votes.add_source(provenance.source_of(filing))])
    if not pay.rows:
        pay.warn("The proxy has no tagged pay-versus-performance data (small companies and funds).")
    if votes.rows:
        votes.warn("Proposals are read from the text. Vote results are in 8-K item 5.07.")
    return datasets(pay_vs_performance=pay, proposals=votes)


def parse_auditor(filing: Any) -> dict[str, Any]:
    xbrl = filing.xbrl()
    if xbrl is None:
        return {}

    def first(concept: str) -> str | None:
        return next((t for t in (values.clean_text(f.get("value"))
                                 for f in _facts(xbrl, f"dei:{concept}")) if t), None)

    return {"auditor": first("AuditorName"), "location": first("AuditorLocation"),
            "pcaob_id": values.parse_int(first("AuditorFirmId")),
            "icfr": values.parse_bool(first("IcfrAuditorAttestationFlag"))}


@method(
    "auditor",
    title="Auditor",
    params=[_COMPANY, Param("limit", "int", default=5, minimum=1, maximum=10,
                            description="annual reports to read")],
    forms=["10-K", "20-F", "40-F"],
    cache=cache.LIST,
)
def auditor(ctx: Context, company: str, limit: int) -> Dataset:
    owner, listed, _ = _docs.company_filings(ctx, company, ["10-K", "20-F", "40-F"], limit=limit * 2)
    # An amendment may carry no auditor tags; the original speaks for its year then.
    table = Dataset(
        "auditor", f"{owner['name']}: auditor",
        [Column("period", "Fiscal year end", "date"), Column("auditor", "Auditor"),
         Column("location", "Location"), Column("pcaob_id", "PCAOB ID", "int"),
         Column("icfr", "Controls attested", "bool"), Column("changed", "Changed", "bool"),
         Column("filed", "Filed", "date"), Column("accession", "Accession")],
        entity=owner,
    )
    years: dict[str, tuple[Any, dict[str, Any]]] = {}
    ordered = sorted(listed, key=lambda f: str(f.filing_date), reverse=True)
    for filing, doc in _docs.read_each(ctx, ordered, "auditor", parse_auditor, table):
        period = values.parse_date(getattr(filing, "report_date", None)) or str(filing.filing_date)
        if doc.get("auditor") and period not in years:
            years[period] = (filing, doc)
        if len(years) == limit:
            break
    kept = sorted(years, reverse=True)
    for index, period in enumerate(kept):
        filing, doc = years[period]
        older = years[kept[index + 1]][1] if index + 1 < len(kept) else None
        changed = None
        if older:
            a, b = doc.get("pcaob_id"), older.get("pcaob_id")
            changed = a != b if a and b else doc["auditor"].casefold() != older["auditor"].casefold()
        table.add_row(period, {**doc, "period": period, "changed": changed,
                               "filed": filing.filing_date, "accession": filing.accession_no},
                      src=[table.add_source(provenance.source_of(filing))])
    if not table.rows:
        table.warn("No tagged auditor: it has been required since fiscal years ending "
                   "after 15 December 2021.")
    return table
