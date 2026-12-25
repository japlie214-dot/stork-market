"""Funds: series, N-PORT, N-CEN, N-CSR, N-PX, N-MFP and 497K."""

from __future__ import annotations

from typing import Any

from rustbar_edgar import cache
from rustbar_edgar import company as companies
from rustbar_edgar import filings as provenance
from rustbar_edgar.clean import checks, names, values
from rustbar_edgar.context import Context
from rustbar_edgar.dataset import datasets
from rustbar_edgar.errors import bad_request, not_found
from rustbar_edgar.methods import _objects as objects
from rustbar_edgar.registry import Param, method

_COMPANY = Param("company", "company", description="registrant, fund ticker, series or class id")
_FILING = Param("accession", "accession", description="one filing; the newest when absent")
_CURSOR = Param("cursor", description="'next' from the previous page")

NPORT = ["NPORT-P", "NPORT-EX"]
NCEN = ["N-CEN"]
NCSR = ["N-CSR", "N-CSRS"]
NPX = ["N-PX"]
NMFP = ["N-MFP3", "N-MFP2"]
P497K = ["497K"]


def _limit(default: int, most: int) -> Param:
    return Param("limit", "int", default=default, minimum=1, maximum=most)


def _open(ctx: Context, company: str | None, accession: str | None, forms: list[str]) -> Any:
    filing = objects.find_filing(company, accession, forms)
    ctx.progress(1, 2, f"{filing.form} {filing.accession_no}")
    return filing


def _context(filing: Any, period: Any = None) -> dict[str, Any]:
    source = provenance.source_of(filing)
    source["period"] = values.parse_date(period) or source.get("period")
    return {"entity": objects.owner(filing), "source": source}


def _one(name: str, title: str, record: dict, about: dict, **options: Any) -> Any:
    return objects.table(name, title, [record], **about, **options)


def _records(frame: Any) -> list[dict]:
    return objects.plain(frame) if frame is not None and len(frame) else []


def _total(figures: list[Any]) -> float | None:
    found = [values.parse_number(v) for v in figures]
    found = [v for v in found if v is not None]
    return sum(found) if found else None


@method("fund", title="Fund series and classes", forms=[], params=[
    Param("company", "company", required=True, description="fund ticker, series/class id or CIK"),
], cache=cache.LIST)
def fund(ctx: Context, company: str) -> Any:
    from edgar.funds import find_fund

    wanted = company.strip().upper()
    if not objects.is_fund(wanted):
        wanted = str(companies.resolve_cik(company))
    found = find_fund(wanted)
    if found is None:
        raise not_found(f"SEC has no fund {company}")
    if hasattr(found, "list_series"):
        registrant, series = found, found.list_series() or []
    else:
        one = getattr(found, "series", None) or found
        registrant, series = getattr(one, "fund_company", None), [one]
    rows = []
    for item in series:
        for share in item.get_classes() or [None]:
            rows.append({
                "series_id": item.series_id,
                "series": values.clean_text(item.name),
                "class_id": getattr(share, "class_id", None),
                "class": values.clean_text(getattr(share, "name", None)),
                "ticker": names.ticker(getattr(share, "ticker", None)),
            })
    if not rows:
        raise not_found(f"SEC lists no series for {company}")
    about = None
    if registrant is not None:
        about = {"cik": names.cik10(registrant.cik), "name": names.firm_name(registrant.name),
                 "tickers": [], "exchanges": []}
    return objects.table("fund_classes", "Fund series and classes", rows, entity=about,
                         key="class_id")


_HOLDING = (
    "name title cusip isin ticker lei balance units value_usd pct_value asset_category "
    "issuer_category investment_country currency_code exchange_rate payoff_profile maturity_date "
    "annualized_rate is_default restricted is_derivative derivative_type notional_amount counterparty"
).split()
_HOLDING_TYPES = {
    "value_usd": "money", "notional_amount": "money", "balance": "float", "exchange_rate": "float",
    "maturity_date": "date", "is_default": "bool", "restricted": "bool", "is_derivative": "bool",
}


@method("fund_holdings", title="Fund holdings", forms=NPORT, params=[
    _COMPANY, _FILING, _CURSOR, _limit(500, 5000),
], cache=cache.LIST)
def fund_holdings(ctx: Context, company: str | None, accession: str | None,
                  cursor: str | None, limit: int) -> Any:
    from edgar.funds.reports import FundReport

    filing = _open(ctx, company, accession, NPORT)
    report = objects.parsed(filing, FundReport.from_filing)
    general, info = report.general_info, report.fund_info
    about = _context(filing, general.rep_period_date)

    every = (_records(report.investment_data(include_ticker_metadata=True))
             if report.has_investments else [])
    for row in every:
        # Only a ticker the filer wrote; one looked up from a CUSIP is a guess.
        if row.get("ticker_resolution_method") != "direct":
            row["ticker"] = None
    every = [{k: row.get(k) for k in _HOLDING} for row in every]
    page, following = objects.paged(every, cursor, limit)
    holdings = objects.table("holdings", f"{report.name}: holdings", page, types=_HOLDING_TYPES,
                             percent=("pct_value", "annualized_rate"), currency="USD",
                             columns=_HOLDING, **about)
    holdings.next = following

    total = _total([row["value_usd"] for row in every])
    totals = _one("fund", report.name, {
        "series": general.series_name,
        "series_id": general.series_id,
        "report_date": general.rep_period_date,
        "fiscal_year_end": general.fiscal_year_end,
        "total_assets": info.total_assets,
        "total_liabilities": info.total_liabilities,
        "net_assets": info.net_assets,
        "holdings_count": len(every),
        "holdings_value": total,
        "percent_of_net_assets": _total([row["pct_value"] for row in every]),
    }, about, currency="USD", percent=("percent_of_net_assets",), types={
        "report_date": "date", "fiscal_year_end": "date", "total_assets": "money",
        "total_liabilities": "money", "net_assets": "money", "holdings_value": "money",
        "holdings_count": "int",
    })
    totals.check(checks.identity(
        "net assets = total assets - liabilities", "1", info.net_assets,
        [(1, info.total_assets), (-1, info.total_liabilities)]))
    # Each holding's stated percentage is its value over net assets.
    net = values.parse_number(info.net_assets)
    stated = [(values.parse_number(r["value_usd"]), values.parse_number(r["pct_value"]))
              for r in every]
    off = sum(1 for v, p in stated
              if net and v is not None and p is not None and abs(v / net * 100 - p) > 0.05)
    totals.check({"name": "holding percentages agree with net assets", "row": "1",
                  "ok": off == 0, "difference": off})
    if company and not accession and not objects.is_fund(company.strip().upper()):
        totals.warn("A registrant can have many series; this is the newest report filed. "
                    "Name a fund ticker or series id for a particular fund.")

    returns = objects.table(
        "monthly_returns", f"{report.name}: monthly total returns, last three months",
        [{"class_id": r.class_id, "month_1": r.return1, "month_2": r.return2,
          "month_3": r.return3}
         for r in getattr(info.return_info, "monthly_total_returns", None) or []],
        percent=("month_1", "month_2", "month_3"), **about)
    flows = objects.table(
        "monthly_flows", f"{report.name}: monthly flows, last three months",
        [{"month": i, **objects.plain(flow)} for i, flow in enumerate(
            (info.monthly_flow1, info.monthly_flow2, info.monthly_flow3), 1) if flow],
        currency="USD", types={"sales": "money", "redemption": "money",
                               "reinvestment": "money"}, **about)
    out = {"holdings": holdings, "fund": totals}
    out.update({t.dataset: t for t in (returns, flows) if t.rows})
    if not every:
        holdings.warn("This report lists no holdings.")
    return datasets(**out)


@method("fund_census", title="Fund annual census", forms=NCEN, params=[
    _COMPANY, _FILING,
], cache=cache.LIST)
def fund_census(ctx: Context, company: str | None, accession: str | None) -> Any:
    from edgar.funds.ncen import FundCensus

    filing = _open(ctx, company, accession, NCEN)
    census = objects.parsed(filing, FundCensus.from_filing)
    about = _context(filing)
    registrant = objects.plain(census.registrant)
    registrant.pop("directors", None)
    single, lists = objects.split(registrant)
    out = {"registrant": _one("registrant", f"{census.name}: registrant", single, about)}

    def add(name: str, rows: list[dict], **options: Any) -> None:
        if rows:
            out[name] = objects.table(name, f"{census.name}: {name.replace('_', ' ')}", rows,
                                      **options, **about)

    series = []
    for item in census.series:
        data = objects.plain(item)
        series.append({k: v for k, v in data.items()
                       if not isinstance(v, (list, dict))})
    add("series", series, currency="USD",
        types={"avg_net_assets": "money", "aggregate_commission": "money"})
    add("service_providers", _records(census.service_providers()))
    add("brokers", _records(census.broker_data()), types={"commission": "money"})
    add("directors", _records(census.director_data()))
    etfs = _records(census.etf_data())
    add("etfs", etfs, percent=("avg_pct_purchased_in_kind", "avg_pct_redeemed_in_kind"),
        types={"creation_unit_size": "shares"})
    return datasets(**out)


@method("fund_report", title="Fund shareholder report", forms=NCSR, params=[
    _COMPANY, _FILING,
], cache=cache.LIST)
def fund_report(ctx: Context, company: str | None, accession: str | None) -> Any:
    from edgar.funds.ncsr import FundShareholderReport

    filing = _open(ctx, company, accession, NCSR)
    report = objects.parsed(filing, FundShareholderReport.from_filing)
    about = _context(filing)
    title = values.clean_text(report.fund_name) or "Fund"
    shares = report.share_classes
    # One filing can report on many funds: asked for by ticker, only the one is shown.
    wanted = (company or "").strip().upper()
    own = [s for s in shares if (s.class_ticker or "").strip().upper() == wanted]
    # The figures of the whole report are its first fund's.
    alone = not own or len(shares) == len(own)
    if not alone:
        shares = own
        title = values.clean_text(own[0].class_name) or title
    # XBRL "pure" values are fractions already.
    summary = _one("fund", title, {
        "fund": title, "report_type": report.report_type,
        "net_assets": report.net_assets if alone else None,
        "portfolio_turnover": report.portfolio_turnover if alone else None,
    }, about, currency="USD",
        types={"net_assets": "money", "portfolio_turnover": "percent"})
    classes, returns, holdings = [], [], []
    for share in shares:
        head = {"class": share.class_name, "ticker": share.class_ticker}
        classes.append({**head, "expense_ratio": share.expense_ratio_pct,
                        "expenses_paid": share.expenses_paid_amt,
                        "advisory_fees_paid": share.advisory_fees_paid,
                        "holdings_count": share.holdings_count})
        returns += [{**head, "period": r.period_label, "return": r.return_pct,
                     "inception_date": r.inception_date} for r in share.annual_returns]
        holdings += [{**head, "holding": h.name, "of_net_assets": h.pct_of_nav,
                      "of_investments": h.pct_of_total_inv} for h in share.holdings]
    if not alone:
        summary.warn("The filing reports on several funds; its net assets and turnover are "
                     "not told apart by fund, so they are left out.")
    out = {"fund": summary}
    for name, rows, types in (
        ("share_classes", classes, {"expense_ratio": "percent", "expenses_paid": "money",
                                    "advisory_fees_paid": "money", "holdings_count": "int"}),
        ("returns", returns, {"return": "percent", "inception_date": "date"}),
        ("top_holdings", holdings, {"of_net_assets": "percent", "of_investments": "percent"}),
    ):
        if rows:
            out[name] = objects.table(name, f"{title}: {name.replace('_', ' ')}", rows,
                                      types=types, currency="USD", **about)
    return datasets(**out)


@method("fund_votes", title="Proxy votes cast", forms=NPX, params=[
    _COMPANY, _FILING, Param("issuer", description="part of a company's name"),
    _CURSOR, _limit(500, 5000),
], cache=cache.LIST)
def fund_votes(ctx: Context, company: str | None, accession: str | None,
               issuer: str | None, cursor: str | None, limit: int) -> Any:
    from edgar.npx import NPX as Report

    filing = _open(ctx, company, accession, NPX)
    report = objects.parsed(filing, Report.from_filing)
    about = _context(filing, report.period_of_report)
    votes = report.proxy_votes
    rows = _records(votes.to_dataframe()) if votes is not None else []
    if issuer:
        rows = [r for r in rows if issuer.casefold() in str(r.get("issuer_name")).casefold()]
    page, following = objects.paged(rows, cursor, limit)
    table = objects.table("votes", f"{about['entity']['name']}: proxy votes", page, types={
        "meeting_date": "date", "total_shares_voted": "shares", "shares_voted": "shares",
        "shares_on_loan": "shares",
    }, **about)
    table.next = following
    if votes is None:
        table.warn("No vote table could be read: the filing may be a notice with no votes.")
    info = _one("report", f"{about['entity']['name']}: N-PX", {
        "fund": report.fund_name, "period": report.period_of_report,
        "report_type": report.report_type, "amendment": report.is_amendment,
        "vote_count": len(rows),
    }, about, types={"period": "date", "vote_count": "int"})
    return datasets(votes=table, report=info)


_SECURITY_TYPES = {
    "maturity_wam": "date", "maturity_wal": "date", "final_maturity": "date",
    "yield": "percent", "pct_of_nav": "percent", "market_value": "money",
    "amortized_cost": "money",
}


@method("money_market", title="Money market fund", forms=NMFP, params=[
    _COMPANY, _FILING, _CURSOR, _limit(500, 5000),
], cache=cache.LIST)
def money_market(ctx: Context, company: str | None, accession: str | None,
                 cursor: str | None, limit: int) -> Any:
    from edgar.funds.nmfp3 import MoneyMarketFund

    filing = _open(ctx, company, accession, NMFP)
    report = objects.parsed(filing, MoneyMarketFund.from_filing)
    general, series = report.general_info, report.series_info
    about = _context(filing, general.report_date)
    title = values.clean_text(general.series_name) or about["entity"]["name"]

    every = _records(report.portfolio_data())
    page, following = objects.paged(every, cursor, limit)
    # N-MFP writes yields and percentages of net assets as fractions.
    holdings = objects.table("holdings", f"{title}: portfolio", page, types=_SECURITY_TYPES,
                             currency="USD", **about)
    holdings.next = following

    money = ["cash", "total_value_portfolio_securities", "amortized_cost_portfolio_securities",
             "total_value_other_assets", "total_value_liabilities", "net_assets"]
    fund_row = {"series": general.series_name, "series_id": general.series_id,
                "report_date": general.report_date, "category": series.fund_category,
                "weighted_average_maturity_days": series.avg_portfolio_maturity,
                "weighted_average_life_days": series.avg_life_maturity,
                **{k: getattr(series, k) for k in money},
                "shares_outstanding": series.shares_outstanding}
    summary = _one("fund", title, fund_row, about, currency="USD", types={
        "report_date": "date", "shares_outstanding": "shares", **dict.fromkeys(money, "money")})
    value = _total([r.get("market_value") for r in every])
    stated = series.total_value_portfolio_securities
    summary.check(checks.identity("portfolio total = sum of securities", "1", stated,
                                  [(1, value)]))

    out = {"holdings": holdings, "fund": summary}
    classes = _records(report.share_class_data())
    if classes:
        out["share_classes"] = objects.table(
            "share_classes", f"{title}: share classes", classes, currency="USD",
            types={"min_investment": "money", "net_assets": "money",
                   "shares_outstanding": "shares"}, **about)
    for name, frame in (("yields", report.yield_history()), ("nav", report.nav_history()),
                        ("liquidity", report.liquidity_history())):
        rows = _records(frame)
        if rows:
            # Every share of assets and yield is a fraction in N-MFP.
            types = {k: "percent" for k in rows[0] if "pct" in k or "percent" in k
                     or "yield" in k}
            out[name] = objects.table(name, f"{title}: {name}", rows, types=types, **about)
    return datasets(**out)


@method("prospectus", title="Fund summary prospectus", forms=P497K, params=[
    _COMPANY, _FILING,
], cache=cache.LIST)
def prospectus(ctx: Context, company: str | None, accession: str | None) -> Any:
    from edgar.funds.prospectus497k import Prospectus497K

    filing = _open(ctx, company, accession, P497K)
    report = objects.parsed(filing, Prospectus497K.from_filing)
    about = _context(filing)
    title = values.clean_text(report.fund_name) or about["entity"]["name"]
    summary = _one("fund", title, {
        "fund": title, "series_id": report.series_id,
        "prospectus_date": report.prospectus_date,
        "objective": report.investment_objective,
        "portfolio_turnover": report.portfolio_turnover,
        "managers": ", ".join(report.portfolio_managers) or None,
    }, about, percent=("portfolio_turnover",), types={"prospectus_date": "date"})
    out = {"fund": summary}

    def add(name: str, frame: Any, **options: Any) -> None:
        rows = _records(frame)
        if rows:
            out[name] = objects.table(name, f"{title}: {name.replace('_', ' ')}", rows,
                                      **options, **about)

    fees = ["management_fee", "twelve_b1_fee", "other_expenses", "total_annual_expenses",
            "fee_waiver", "net_expenses"]
    fee_rows = [r for r in _records(report.fees) if any(r.get(k) is not None for k in fees)]
    for row in fee_rows:
        # A waiver is an amount taken off, whichever sign the page prints.
        if row.get("fee_waiver") is not None:
            row["fee_waiver"] = abs(values.parse_number(row["fee_waiver"]))
    if fee_rows:
        out["fees"] = objects.table("fees", f"{title}: fees", fee_rows, percent=fees, **about)
        for number, row in enumerate(fee_rows, 1):
            out["fees"].check(checks.identity(
                "net expenses = total - waiver", str(number), row.get("net_expenses"),
                [(1, row.get("total_annual_expenses")), (-1, row.get("fee_waiver"))]))

    years = ("1yr", "3yr", "5yr", "10yr")
    examples = [r for r in _records(report.expense_example)
                if any(r.get(k) is not None for k in years)]
    if examples:
        example = objects.table("expense_example", f"{title}: cost of $10,000", examples,
                                currency="USD", types=dict.fromkeys(years, "money"), **about)
        out["expense_example"] = example
        annual = {(r.get("class_name"), r.get("ticker")):
                  values.parse_number(r.get("net_expenses") or r.get("total_annual_expenses"))
                  for r in fee_rows}
        for number, row in enumerate(examples, 1):
            # One year costs at least about the annual fee on $10,000 (percent x 100).
            rate = annual.get((row.get("class_name"), row.get("ticker")))
            first = values.parse_number(row.get("1yr"))
            later = [values.parse_number(row[k]) for k in years if row.get(k) is not None]
            if (rate and first is not None and first < rate * 80) or later != sorted(later):
                for column in years:
                    if row.get(column) is not None:
                        example.flag(str(number), column, "suspect")
                example.warn("The expense example does not fit the fees; it was likely "
                             "misread from the page. Check the filing.")
    add("performance", report.performance, percent=("1yr", "5yr", "10yr", "since_inception"))
    if len(out) == 1:
        summary.warn("No fee or performance table could be read from this prospectus.")
    else:
        summary.warn("Fee and performance tables are read from the page's HTML; "
                     "check them against the filing.")
    return datasets(**out)
