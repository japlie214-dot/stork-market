"""A company's facts are read once, whoever asks for them meanwhile."""

import threading
import time
from datetime import date
from types import SimpleNamespace

from rustbar_edgar.context import Context
from rustbar_edgar.methods import _facts_data as data


def test_companies_asked_for_together_are_each_read_once(monkeypatch):
    read = []

    def facts(cik):
        read.append(cik)
        time.sleep(0.02)
        return object()

    monkeypatch.setattr("edgar.entity.entity_facts.get_company_facts", facts)
    monkeypatch.setattr(data.companies, "resolve", lambda c: SimpleNamespace(cik=int(c), name=c))
    monkeypatch.setattr(data, "build", lambda found, _: SimpleNamespace(cik=found.cik))
    monkeypatch.setattr(data, "_lag", lambda *_: None)
    monkeypatch.setattr(data, "_absent", lambda *_: [])
    monkeypatch.setattr(data, "_costs_by_product", lambda *_: [])
    monkeypatch.setattr(data, "_own_spending", lambda *_: ([], True))
    asks = [threading.Thread(target=data.load, args=(Context(), str(c)))
            for _ in range(4) for c in (1, 2, 3)]
    for ask in asks:
        ask.start()
    for ask in asks:
        ask.join()
    assert sorted(read) == [1, 2, 3]
    data.load(Context(refresh=True), "1")
    assert read.count(1) == 2
    for c in range(10, 10 + data._KEPT):
        data.load(Context(), str(c))
    assert len(data._recent) == data._KEPT and 1 not in data._recent


INSTANCE = """<xbrl xmlns="http://www.xbrl.org/2003/instance" xmlns:ifrs-full="https://xbrl.ifrs.org/taxonomy/2025"
 xmlns:tsm="http://tsm/2025" xmlns:iso4217="http://www.xbrl.org/2003/iso4217"
 xmlns:xbrldi="http://xbrl.org/2006/xbrldi" xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance">
<context id="y"><entity><identifier scheme="http://www.sec.gov/CIK">0001046179</identifier></entity>
 <period><startDate>2025-01-01</startDate><endDate>2025-12-31</endDate></period></context>
<context id="part"><entity><identifier scheme="http://www.sec.gov/CIK">0001046179</identifier><segment>
 <xbrldi:explicitMember dimension="ifrs-full:SegmentsAxis">tsm:FoundryMember</xbrldi:explicitMember></segment></entity>
 <period><startDate>2025-01-01</startDate><endDate>2025-12-31</endDate></period></context>
<unit id="twd"><measure>iso4217:TWD</measure></unit>
<unit id="each"><divide><unitNumerator><measure>iso4217:TWD</measure></unitNumerator>
 <unitDenominator><measure>shares</measure></unitDenominator></divide></unit>
<ifrs-full:Revenue contextRef="y" unitRef="twd" decimals="-5">3809054300000</ifrs-full:Revenue>
<ifrs-full:Revenue contextRef="part" unitRef="twd" decimals="-5">1</ifrs-full:Revenue>
<ifrs-full:BasicEarningsLossPerShare contextRef="y" unitRef="each" decimals="2">66.25</ifrs-full:BasicEarningsLossPerShare>
<ifrs-full:CostOfSales contextRef="y" unitRef="twd" xsi:nil="true"/>
<tsm:Own contextRef="y" unitRef="twd" decimals="0">5</tsm:Own>
</xbrl>"""


def test_a_filings_own_figures_read_as_companyfacts_would_hold_them():
    from edgar.xbrl import XBRL

    xbrl = XBRL()
    xbrl.parser.parse_instance_content(INSTANCE)
    facts = data.facts_of(xbrl, "0001628280-26-025362", "20-F", date(2026, 4, 16))
    assert {(f.concept, f.value, f.unit, f.start, f.end, f.decimals) for f in facts} == {
        ("ifrs-full:Revenue", 3809054300000, "TWD", date(2025, 1, 1), date(2025, 12, 31), -5),
        ("ifrs-full:BasicEarningsLossPerShare", 66.25, "TWD per share",
         date(2025, 1, 1), date(2025, 12, 31), 2),
    }
    assert {f.accession for f in facts} == {"0001628280-26-025362"}


def test_a_cost_given_only_by_product_is_added_up(monkeypatch):
    """General Electric's: goods and services on the statement, no line for both."""
    def context(name, *members):
        parts = "".join(f'<xbrldi:explicitMember dimension="{a}">{m}</xbrldi:explicitMember>'
                        for a, m in members)
        return (f'<context id="{name}"><entity><identifier scheme="http://www.sec.gov/CIK">40545'
                f'</identifier><segment>{parts}</segment></entity><period><startDate>2025-01-01'
                f'</startDate><endDate>2025-12-31</endDate></period></context>')

    product = ("srt:ProductOrServiceAxis", "us-gaap:ProductMember")
    service = ("srt:ProductOrServiceAxis", "us-gaap:ServiceMember")
    joint = ("us-gaap:TypeOfArrangementAxis", "us-gaap:CollaborativeArrangementMember")
    cost = "us-gaap:CostOfGoodsAndServicesSold"
    figures = "".join(f'<{cost} contextRef="{c}" unitRef="usd" decimals="-6">{v}</{cost}>'
                      for c, v in (("p", 12382000000), ("s", 16586000000), ("sj", 4941000000)))
    text = (INSTANCE.split("<context")[0].replace("xmlns:tsm", 'xmlns:us-gaap="http://fasb.org/us-gaap/2025" xmlns:tsm')
            + context("p", product) + context("s", service) + context("sj", service, joint)
            + '<unit id="usd"><measure>iso4217:USD</measure></unit>' + figures + "</xbrl>")
    from edgar.xbrl import XBRL

    xbrl = XBRL()
    xbrl.parser.parse_instance_content(text)
    nodes = {n: None for n in ("us-gaap_CostOfGoodsAndServicesSold", "us-gaap_ProductMember",
                               "us-gaap_ServiceMember")}
    monkeypatch.setattr(xbrl, "get_all_statements", lambda: [{"type": "IncomeStatement", "role": "r"}])
    xbrl.presentation_trees["r"] = SimpleNamespace(all_nodes=nodes)
    [total] = data.facts_of(xbrl, "a", "10-K", date(2026, 1, 29))
    assert (total.concept, total.value, total.unit) == (cost, 28_968_000_000, "USD")
    assert total.flags == ("derived",)
