"""Other filers: business development companies, ABS, municipal advisors, ATS."""

from __future__ import annotations

from typing import Any

from rustbar_edgar import cache
from rustbar_edgar import filings as provenance
from rustbar_edgar.clean import checks, names, values
from rustbar_edgar.context import Context
from rustbar_edgar.dataset import datasets
from rustbar_edgar.errors import no_data
from rustbar_edgar.methods import _objects as objects
from rustbar_edgar.registry import Param, method

_COMPANY = Param("company", "company", description="ticker, CIK or name")
_FILING = Param("accession", "accession", description="one filing; the newest when absent")
_CURSOR = Param("cursor", description="'next' from the previous page")
_LIMIT = Param("limit", "int", default=500, minimum=1, maximum=5000)


def one_row_each(rows: list[dict[str, Any]]) -> list[dict[str, Any]]:
    """Investments without the totals of an issuer that stand among them.

    Ares tags "Ivy Hill | Affiliated Issuer" beside "Ivy Hill | Member interest | Affiliated
    Issuer" and the rest of what it holds of Ivy Hill: added up, that is Ivy Hill twice.
    """
    def parts(row: dict[str, Any]) -> list[str]:
        found = [p.strip() for p in str(row.get("identifier") or "").split("|")]
        return [p for p in found if p and not p.lower().endswith(("affiliated issuer", "affiliate issuer",
                                                                 "controlled affiliate company"))]

    split = {parts(r)[0] for r in rows if len(parts(r)) > 1}
    # One of Ares' has a comma for the bar: "Visual Edge, LLC, First lien loan 2".
    sold = [parts(r)[0] for r in rows
            if len(parts(r)) == 1 and r.get("investment_type") not in (None, "", "Unclassified")]
    split |= {n for r in rows if r.get("investment_type") == "Unclassified" and len(parts(r)) == 1
              and any(other.startswith(f"{(n := parts(r)[0])}, ") for other in sold)}
    out = []
    for row in rows:
        names = parts(row)
        if len(names) == 1 and names[0] in split:
            continue
        if len(names) > 1:
            # edgartools looks for the kind of loan inside the name, too.
            row = {**row, "company_name": names[0], "investment_type": names[1]}
        out.append(row)
    return out


@method("bdc", title="Business development companies", forms=[], params=[
    _COMPANY, _FILING,
    Param("form", default="10-Q", choices=("10-Q", "10-K"), description="report to read"),
    _CURSOR, _LIMIT,
], cache=cache.LIST)
def bdc(ctx: Context, company: str | None, accession: str | None, form: str,
        cursor: str | None, limit: int) -> Any:
    if not company and not accession:
        from edgar.bdc import get_bdc_list

        listed = [objects.plain(entity) for entity in get_bdc_list()]
        page, following = objects.paged(listed, cursor, limit)
        out = objects.table("bdcs", "Business development companies", page, key="cik",
                            types={"last_filing_date": "date"})
        out.next = following
        return out

    from edgar.bdc.investments import PortfolioInvestments

    forms = ["10-Q", "10-K"] if accession else [form]
    filing = objects.find_filing(company, accession, forms)
    ctx.progress(1, 3, f"{filing.form} {filing.accession_no}")
    xbrl = filing.xbrl()
    found = PortfolioInvestments.from_xbrl(xbrl) if xbrl is not None else None
    if not found:
        raise no_data(f"{filing.form} {filing.accession_no} has no readable schedule of investments")
    source = provenance.source_of(filing)
    source["period"] = values.parse_date(found.period) or source.get("period")
    about = {"entity": objects.owner(filing), "source": source}
    fields = ("company_name investment_type industry fair_value cost principal_amount shares "
              "interest_rate pik_rate spread percent_of_net_assets identifier").split()
    every = one_row_each([{k: getattr(item, k) for k in fields} for item in found])
    page, following = objects.paged(every, cursor, limit)
    name = about["entity"]["name"]
    # edgartools gives rates and shares of net assets as fractions.
    holdings = objects.table("investments", f"{name}: schedule of investments", page, types={
        "fair_value": "money", "cost": "money", "principal_amount": "money", "shares": "shares",
        "interest_rate": "percent", "pik_rate": "percent", "spread": "percent",
        "percent_of_net_assets": "percent",
    }, currency="USD", **about)
    holdings.next = following
    total = sum((values.parse_number(r["fair_value"]) or 0) for r in every)
    stated = found._reported_total_fair_value
    summary = objects.table("totals", f"{name}: totals", [{
        "period": found.period, "investments": len(every), "fair_value": total,
        "reported_fair_value": stated,
    }], types={"period": "date", "investments": "int", "fair_value": "money",
               "reported_fair_value": "money"}, currency="USD", **about)
    summary.check(checks.identity("investments add up to the reported total", "1", stated,
                                  [(1, total)]))
    return datasets(investments=holdings, totals=summary)


#: ABS-EE writes rates and occupancy as fractions; "coverage percentage" is a multiple.
def _asset_types(columns: list[str]) -> dict[str, str]:
    out = {}
    for name in columns:
        if "debt_service_coverage" in name and "percentage" in name:
            out[name] = "ratio"
        elif name.endswith("percentage"):
            out[name] = "percent"
        elif name.endswith("_amount"):
            out[name] = "money"
        elif name.endswith("_date"):
            out[name] = "date"
    return out


@method("abs", title="Asset-backed securities", forms=["10-D", "ABS-EE"], params=[
    _COMPANY, _FILING, _CURSOR, _LIMIT,
], cache=cache.LIST)
def asset_backed(ctx: Context, company: str | None, accession: str | None,
                 cursor: str | None, limit: int) -> Any:
    filing = objects.find_filing(company, accession, ["ABS-EE", "10-D"])
    ctx.progress(1, 3, f"{filing.form} {filing.accession_no}")
    about = {"entity": objects.owner(filing), "source": provenance.source_of(filing)}
    name = about["entity"]["name"]
    out: dict[str, Any] = {}
    data = None
    if filing.form.upper().startswith("10-D"):
        from edgar.abs import TenD

        report = TenD(filing)
        period = report.distribution_period
        record = {
            "issuing_entity": names.firm_name(getattr(report.issuing_entity, "name", None)),
            "issuing_cik": names.cik10(getattr(report.issuing_entity, "cik", None)),
            "depositor": names.firm_name(getattr(report.depositor, "name", None)),
            "sponsors": ", ".join(names.firm_name(s.name) for s in report.sponsors) or None,
            "period_start": getattr(period, "start_date", None),
            "period_end": getattr(period, "end_date", None),
            "asset_class": report.abs_type.value,
            "security_classes": ", ".join(report.security_classes) or None,
        }
        out["report"] = objects.table("report", f"{name}: distribution report", [record],
                                      types={"period_start": "date", "period_end": "date"},
                                      **about)
        if report.has_asset_data:
            data = report.asset_data
    else:
        from edgar.abs import AssetData

        data = objects.parsed(filing, AssetData.from_filing)
    if data is not None:
        ctx.progress(2, 3, "asset data")
        frame = data.assets
        start, following = objects.paged(range(len(frame)), cursor, limit)
        rows = objects.plain(frame.iloc[start.start:start.stop])
        assets = objects.table("assets", f"{name}: asset-level data", rows,
                               types=_asset_types([objects.snake(c) for c in frame.columns]),
                               currency="USD", **about)
        assets.next = following
        for column, count in data.info.coercion_failures.items():
            assets.cleaned("unreadable", count, f"{column}: set to null")
        out["assets"] = assets
        single = objects.plain(data.summary())
        for breakdown in ("top_states", "top_makes", "property_types"):
            counts = single.pop(breakdown, None)
            if counts:
                out[breakdown] = objects.table(
                    breakdown, f"{name}: {objects.label(breakdown).lower()}",
                    [{"name": k, "assets": v} for k, v in data.summary().__dict__[breakdown].items()],
                    types={"assets": "int"}, **about)
        out["pool"] = objects.table("pool", f"{name}: pool summary", [single], types={
            "total_original_amount": "money", "total_current_balance": "money",
            "weighted_avg_interest_rate": "percent",
        }, currency="USD", **about)
    if not out:
        raise no_data(f"{filing.accession_no} has no asset-backed data")
    return datasets(**out)


def _whole(ctx: Context, company: str | None, accession: str | None, forms: list[str],
           parse: Any) -> Any:
    filing = objects.find_filing(company, accession, forms)
    ctx.progress(1, 2, f"{filing.form} {filing.accession_no}")
    found = objects.parsed(filing, parse)
    return datasets(**objects.everything(
        found, f"{names.firm_name(filing.company)}: {filing.form}",
        entity=objects.owner(filing), source=provenance.source_of(filing)))


@method("muni_advisors", title="Municipal advisors", forms=["MA-I"], params=[
    _COMPANY, _FILING,
], cache=cache.LIST)
def muni_advisors(ctx: Context, company: str | None, accession: str | None) -> Any:
    from edgar.muniadvisors import MunicipalAdvisorForm

    return _whole(ctx, company, accession, ["MA-I"], MunicipalAdvisorForm.from_filing)


@method("ats", title="Alternative trading systems", forms=["ATS-N", "ATS-N-W", "ATS-N-C"], params=[
    _COMPANY, _FILING,
], cache=cache.LIST)
def ats(ctx: Context, company: str | None, accession: str | None) -> Any:
    def parse(filing: Any) -> Any:
        from edgar import ats as module
        from edgar.xmlfiling import XmlFiling

        form = filing.form.upper()
        if form.startswith("ATS-N-W"):
            return module.AlternativeTradingSystemWithdrawal.from_filing(filing)
        if form.startswith("ATS-N-C"):
            return XmlFiling.from_filing(filing)
        return module.AlternativeTradingSystem.from_filing(filing)

    return _whole(ctx, company, accession, ["ATS-N", "ATS-N-W", "ATS-N-C"], parse)
