"""Fund, filer and general methods over recorded filings; no network."""

import gzip
import shutil
from datetime import date
from decimal import Decimal
from pathlib import Path
from types import SimpleNamespace

import pytest

from rustbar_edgar.errors import ServiceError
from rustbar_edgar.methods import _objects as objects
from conftest import rows

HERE = Path(__file__).parent
FUNDS = HERE / "fixtures" / "funds"
RECORDED = HERE / "recorded"


class Filing:
    def __init__(self, form, xml=None, html=None, **more):
        self.form, self._xml, self._html = form, xml, html
        self.accession_no = "0000000001-26-000001"
        self.accession_number = self.accession_no
        self.cik, self.company, self.filing_date = 36405, "VANGUARD INDEX FUNDS", date(2026, 3, 2)
        self.__dict__.update(more)

    def xml(self):
        return self._xml

    def html(self):
        return self._html


@pytest.fixture
def filed(monkeypatch):
    def use(filing):
        monkeypatch.setattr(objects, "find_filing", lambda *a: filing)
        return filing

    return use


def table(result, name):
    return result["datasets"][name]


def read(path):
    data = path.read_bytes()
    return (gzip.decompress(data) if path.name.endswith(".gz") else data).decode("utf-8", "replace")


def no_secrets(result):
    assert "ccc" not in [c["key"].split("_")[-1] for t in result["datasets"].values()
                         for c in t["columns"]]


def test_an_etfs_ticker_is_the_fund_not_its_trust(monkeypatch):
    """SCHG once answered with whichever Schwab fund had filed last."""
    import edgar.funds
    from edgar.funds import core

    own, sister = Filing("NPORT-P"), Filing("NPORT-P")
    series = SimpleNamespace(get_filings=lambda form: [own])
    monkeypatch.setattr(core, "is_fund_class_ticker", lambda t: t == "SCHG")
    monkeypatch.setattr(edgar.funds, "find_fund", lambda t: SimpleNamespace(series=series))
    trust = SimpleNamespace(get_filings=lambda form: [sister])
    monkeypatch.setattr(objects.companies, "resolve", lambda t: trust)
    assert objects.find_filing("schg", None, ["NPORT-P"]) is own
    assert objects.find_filing("NVDA", None, ["NPORT-P"]) is sister
    assert objects.find_filing("1454889", None, ["NPORT-P"]) is sister


@pytest.mark.parametrize("name", ["NPORT.Dupree.xml", "NPORT.AdvancedSeries.xml"])
def test_fund_holdings(run, filed, name):
    filed(Filing("NPORT-P", read(RECORDED / "data" / name)))
    result = run("fund_holdings", company="36405", limit=5)
    holdings = table(result, "holdings")
    got = rows(holdings)
    totals = rows(table(result, "fund"))[0]
    assert len(got) <= 5 and totals["holdings_count"] >= len(got)
    assert "pct_value" in [c["key"] for c in holdings["columns"]]
    if not got:
        assert holdings["warnings"]
        return
    written = read(RECORDED / "data" / name)
    assert all(r["ticker"] is None or f"value=\"{r['ticker']}\"" in written for r in got)
    first = got[0]
    # Percentages arrive in percent and leave as fractions.
    assert first["pct_value"] == pytest.approx(first["value_usd"] / totals["net_assets"], abs=1e-3)
    assert all(c["ok"] for c in table(result, "fund")["checks"])
    assert holdings["sources"][0]["form"] == "NPORT-P"


def test_fund_census(run, filed):
    filed(Filing("N-CEN", read(FUNDS / "ncen.xml.gz")))
    result = run("fund_census", company="36405")
    assert rows(table(result, "registrant"))[0]["cik"].startswith("0")
    assert rows(table(result, "series"))
    no_secrets(result)


def test_fund_votes(run, filed):
    votes = read(FUNDS / "npx_votes.xml")
    document = SimpleNamespace(document="proxytable.xml", display_extension=".xml", content=votes)
    filed(Filing("N-PX", read(FUNDS / "npx_primary.xml"),
                 attachments=SimpleNamespace(data_files=[document], documents=[])))
    result = run("fund_votes", company="36405", limit=3)
    got = rows(table(result, "votes"))
    assert got and got[0]["issuer_name"]
    assert got[0]["meeting_date"][4] == "-"
    assert isinstance(got[0]["shares_voted"], (int, float))


NMFP = """<?xml version="1.0"?><edgarSubmission xmlns="http://www.sec.gov/edgar/nmfp3"><formData>
<generalInfo><reportDate>2026-02-28</reportDate><cik>36405</cik><nameOfSeries>Cash Fund</nameOfSeries>
<seriesId>S000000001</seriesId><totalShareClassesInSeries>0</totalShareClassesInSeries></generalInfo>
<seriesLevelInfo><moneyMarketFundCategory>Government</moneyMarketFundCategory>
<totalValuePortfolioSecurities>1000.00</totalValuePortfolioSecurities>
<netAssetOfSeries>1001.00</netAssetOfSeries></seriesLevelInfo>
<scheduleOfPortfolioSecuritiesInfo><nameOfIssuer>US Treasury</nameOfIssuer>
<CUSIPMember>912797AA1</CUSIPMember><yieldOfTheSecurityAsOfReportingDate>0.0431</yieldOfTheSecurityAsOfReportingDate>
<includingValueOfAnySponsorSupport>1000.00</includingValueOfAnySponsorSupport>
<percentageOfMoneyMarketFundNetAssets>0.999</percentageOfMoneyMarketFundNetAssets>
</scheduleOfPortfolioSecuritiesInfo></formData></edgarSubmission>"""


def test_money_market(run, filed):
    filed(Filing("N-MFP3", NMFP))
    result = run("money_market", company="36405")
    holding = rows(table(result, "holdings"))[0]
    assert (holding["yield"], holding["pct_of_nav"], holding["market_value"]) == (
        0.0431, 0.999, 1000)
    assert table(result, "fund")["checks"][0]["ok"]


def test_fund_report(run, filed, monkeypatch):
    from edgar.funds.ncsr import (AnnualReturn, FundShareholderReport, Holding,
                                  ShareClassInfo)

    share = ShareClassInfo(class_name="Investor", expense_ratio_pct=Decimal("0.0014"),
                           annual_returns=[AnnualReturn(period_label="1yr",
                                                        return_pct=Decimal("0.12"))],
                           holdings=[Holding(name="Apple", pct_of_nav=Decimal("0.07"))])
    report = FundShareholderReport(fund_name="Index Fund", report_type="Annual",
                                   net_assets=Decimal("5000"), share_classes=[share])
    monkeypatch.setattr(FundShareholderReport, "from_filing", classmethod(lambda c, f: report))
    filed(Filing("N-CSR"))
    result = run("fund_report", company="36405")
    assert rows(table(result, "share_classes"))[0]["expense_ratio"] == 0.0014
    assert rows(table(result, "top_holdings"))[0]["of_net_assets"] == 0.07


def test_a_report_on_many_funds_shows_the_one_asked_for(run, filed, monkeypatch):
    from edgar.funds.ncsr import FundShareholderReport, ShareClassInfo

    classes = [ShareClassInfo(class_name=n, class_ticker=t, expense_ratio_pct=Decimal(r))
               for n, t, r in (("Dividend ETF", "SCHY", "0.0008"), ("Growth ETF", "SCHG", "0.0004"))]
    report = FundShareholderReport(fund_name="Dividend ETF", report_type="Annual",
                                   portfolio_turnover=Decimal("0.29"), share_classes=classes)
    monkeypatch.setattr(FundShareholderReport, "from_filing", classmethod(lambda c, f: report))
    filed(Filing("N-CSR"))
    result = run("fund_report", company="schg")
    fund = rows(table(result, "fund"))[0]
    assert (fund["fund"], fund["portfolio_turnover"]) == ("Growth ETF", None)
    assert [r["expense_ratio"] for r in rows(table(result, "share_classes"))] == [0.0004]


@pytest.mark.parametrize("name", ["2023q1-1496608.html", "2025q3-845376.html"])
def test_prospectus(run, filed, name):
    page = read(RECORDED / "tests" / "fixtures" / "prospectus_497k" / name)
    filed(Filing("497K", html=page, header=SimpleNamespace(), text=lambda: ""))
    result = run("prospectus", company="36405")
    if name.startswith("2023"):
        # edgartools reads nothing from this page's fee table: no row of blanks.
        assert "fees" not in result["datasets"]
        return
    fees = rows(table(result, "fees"))
    # A fund fee of one percent is 0.01, not 1.
    assert fees[0]["total_annual_expenses"] == 0.0044
    assert fees[0]["fee_waiver"] == 0.0001 and table(result, "fees")["checks"][0]["ok"]
    example = table(result, "expense_example")
    assert example["rows"][0]["flags"]["1yr"] == ["suspect"]


def test_fund_classes(run, monkeypatch):
    import edgar.funds

    share = SimpleNamespace(class_id="C000000001", name="Investor", ticker="VFINX")
    company = SimpleNamespace(cik=36405, name="VANGUARD INDEX FUNDS")
    series = SimpleNamespace(series_id="S000000001", name="500 Index", fund_company=company,
                             get_classes=lambda: [share])
    monkeypatch.setattr(edgar.funds, "find_fund", lambda text: series)
    got = rows(run("fund", company="S000000001"))
    assert got[0]["ticker"] == "VFINX"


def test_bdc(run, filed, monkeypatch):
    from edgar.bdc.investments import PortfolioInvestment, PortfolioInvestments

    found = PortfolioInvestments(
        [PortfolioInvestment(identifier="a", company_name="Acme", investment_type="First lien",
                             fair_value=Decimal("100"), interest_rate=0.11)],
        period="2025-12-31", reported_total_fair_value=Decimal("100"))
    monkeypatch.setattr(PortfolioInvestments, "from_xbrl", classmethod(lambda c, x: found))
    filed(Filing("10-K", xbrl=lambda: object()))
    result = run("bdc", company="36405", form="10-K")
    assert rows(table(result, "investments"))[0]["interest_rate"] == 0.11
    assert table(result, "totals")["checks"][0]["ok"]


@pytest.mark.parametrize("name", [
    "bank_2025-bnk49_0001888524-26-019640_ex102.xml",
    "woart_2022c_0001104659-26-111517_first25.xml",
])
def test_abs(run, filed, monkeypatch, name):
    from edgar.abs import AssetData

    data = AssetData.from_xml(read(RECORDED / "tests" / "fixtures" / "absee" / name))
    monkeypatch.setattr(AssetData, "from_filing", classmethod(lambda c, f: data))
    filed(Filing("ABS-EE"))
    result = run("abs", company="36405", limit=2)
    assets = table(result, "assets")
    kinds = {c["key"]: c["type"] for c in assets["columns"]}
    rate = next(k for k in kinds if "interest_rate" in k and k.endswith("percentage"))
    assert kinds[rate] == "percent"
    assert all(r[rate] is None or r[rate] < 1 for r in rows(assets))
    assert len(assets["rows"]) == 2 and assets["next"] == "2"


def test_muni_and_ats(run, filed):
    filed(Filing("MA-I", read(RECORDED / "data" / "MuniAdvisors" / "goldman.MA-I.xml")))
    result = run("muni_advisors", company="36405")
    assert rows(table(result, "summary"))
    no_secrets(result)
    filed(Filing("ATS-N-W", read(FUNDS / "ats-n-w.xml")))
    result = run("ats", company="36405")
    assert rows(table(result, "summary"))
    no_secrets(result)


@pytest.mark.parametrize("form, name", [
    ("D", "D.1685REIT.xml"), ("C", "pickleball.FormC.xml"), ("MA-I", "MuniAdvisors/goldman.MA-I.xml"),
])
def test_form_data(run, monkeypatch, form, name):
    from edgar.muniadvisors import MunicipalAdvisorForm
    from edgar.offerings import FormC, FormD

    xml = read(RECORDED / "data" / name)
    build = {
        "D": lambda f: FormD.from_xml(xml),
        "C": lambda f: FormC.from_xml(xml, form=form),
        "MA-I": MunicipalAdvisorForm.from_filing,
    }[form]
    filing = Filing(form, xml)
    filing.obj = lambda: build(filing)
    monkeypatch.setattr("rustbar_edgar.filings.get_filing", lambda accession: filing)
    result = run("form_data", accession=filing.accession_no)
    assert rows(table(result, "summary"))
    no_secrets(result)


def test_form_data_without_an_object(run, monkeypatch):
    filing = Filing("424H", obj=lambda: None)
    monkeypatch.setattr("rustbar_edgar.filings.get_filing", lambda accession: filing)
    with pytest.raises(ServiceError) as failed:
        run("form_data", accession=filing.accession_no)
    assert failed.value.kind == "no_data"
