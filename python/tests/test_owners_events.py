"""Owners, events and governance over filings recorded by edgartools. Offline."""

from datetime import date
from pathlib import Path
from types import SimpleNamespace

import pytest

from rustbar_edgar import dataset
from rustbar_edgar.methods import _docs
from conftest import rows

REC = Path(__file__).parent / "recorded"
APPLE = dataset.entity(320193, "Apple Inc.", ["AAPL"])


def read(path: str) -> str:
    return (REC / path).read_text(encoding="utf-8")


class Fake:
    def __init__(self, number, form, filed, xml=None, period=None, attachments=(), items=""):
        self.accession_no = f"0000000000-26-{number:06d}"
        self.form, self.filing_date, self.cik = form, date.fromisoformat(filed), 320193
        self.report_date, self.items, self.attachments = period, items, list(attachments)
        self._xml = xml

    def xml(self):
        return self._xml


@pytest.fixture
def listed(monkeypatch):
    def use(*filings, owner=APPLE):
        def fake(ctx, company, forms, **kwargs):
            wanted = {f for form in forms for f in (form, form + "/A")}
            return owner, [f for f in filings if f.form in wanted], False

        monkeypatch.setattr(_docs, "company_filings", fake)

    return use


def test_insiders(run, listed):
    xml = read("data/ownership/374WaterForm4.xml")
    water = dataset.entity(933972, "374Water Inc.")
    listed(Fake(1, "4", "2025-05-02", xml), owner=water)
    out = run("insiders", company="x")["datasets"]
    grant = rows(out["transactions"])[0]
    assert grant["insider"] == "Rajesh Ramaswamy Melkote"
    assert (grant["shares"], grant["price"], grant["value"]) == (757756, 0, 0)
    assert grant["action"] == "Grant or award from the company"
    assert grant["plan_10b5_1"] is False
    option = rows(out["derivatives"])[0]
    assert (option["exercise_price"], option["expires"]) == (0.33, "2035-04-29")
    assert option["exercisable"] is None and "Vesting" in option["footnotes"]


def test_amended_insider_line_is_replaced(run, listed):
    xml = read("data/ownership/374WaterForm4.xml")
    listed(Fake(1, "4", "2025-05-02", xml),
           Fake(2, "4/A", "2025-05-09", xml.replace("757756", "700000")),
           owner=dataset.entity(933972, "374Water Inc."))
    out = run("insiders", company="x")["datasets"]
    assert [r["shares"] for r in rows(out["transactions"])] == [700000]


def test_planned_sales(run, listed):
    listed(Fake(1, "144", "2023-04-13", read("data/xml/apple.144.xml")))
    out = run("planned_sales", company="AAPL")["datasets"]
    sale = rows(out["planned"])[0]
    assert (sale["seller"], sale["shares"], sale["sale_date"]) == ("Luca Maestri", 69996, "2023-04-13")
    assert sale["percent"] == pytest.approx(69996 / 15821946000)
    assert sale["plan_adopted"] == "2022-11-15"
    assert rows(out["past_sales"])[0]["proceeds"] == 32932


def _bofa(number, quarter, filed, period, form="13F-HR"):
    folder = "tests/fixtures/13f/bofa-1848/"
    parts = [
        SimpleNamespace(document="primary.xml", document_type="13F-HR",
                        content=read(f"{folder}primary-{quarter}.xml")),
        SimpleNamespace(document="table.xml", document_type="INFORMATION TABLE",
                        content=read(f"{folder}infotable-{quarter}.xml")),
    ]
    return Fake(number, form, filed, period=period, attachments=parts)


def test_13f_changes(run, listed):
    listed(_bofa(2, "q3-2024", "2024-11-14", "2024-09-30"),
           _bofa(1, "q2-2024", "2024-08-14", "2024-06-30"))
    out = run("institution", company="x")["datasets"]
    held = rows(out["holdings"])
    assert held and {r["status"] for r in held} <= {"new", "added", "reduced", "closed", "unchanged"}
    for r in held:
        assert r["share_change"] == r["shares"] - r["prior_shares"]
    summary = rows(out["summary"])[0]
    assert summary["value"] == sum(r["value"] for r in held)
    assert summary["prior_period"] == "2024-06-30"
    assert out["holdings"]["checks"]


def test_13g_and_13d(run, listed):
    g = read("tests/data/beneficial_ownership/schedule13g.xml")
    listed(Fake(2, "SCHEDULE 13G/A", "2025-12-05", g.replace(">5.1<", ">6.2<")),
           Fake(1, "SCHEDULE 13G", "2025-11-26", g),
           Fake(3, "SC 13D", "2019-01-01"), owner=dataset.entity(1909747, "Marex Group PLC"))
    out = run("large_holders", company="x")["datasets"]
    now = rows(out["current"])
    assert [(r["holder"], r["percent"], r["shares"]) for r in now] == [
        ("Marex Securities Products Inc.", 0.062, 10000000),
        ("Marex Group PLC", 0.062, 10000000),
    ]
    assert now[0]["cusip"] == "48213Y107"
    assert len(out["history"]["rows"]) == 5
    assert "stakes" not in out


def test_a_companys_own_stakes_are_not_its_holders(run, listed):
    g = read("tests/data/beneficial_ownership/schedule13g.xml")
    listed(Fake(1, "SCHEDULE 13G", "2025-11-26", g), owner=dataset.entity(1045810, "NVIDIA Corp"))
    out = run("large_holders", company="x")["datasets"]
    assert not out["current"]["rows"] and len(out["stakes"]["rows"]) == 2


def test_who_sold_out_is_no_holder(run, listed):
    g = read("tests/data/beneficial_ownership/schedule13g.xml")
    assert ">10000000<" in g
    listed(Fake(2, "SCHEDULE 13G/A", "2025-12-05", g.replace(">10000000.00<", ">0<").replace(">10000000<", ">0<")),
           Fake(1, "SCHEDULE 13G", "2025-11-26", g), owner=dataset.entity(1909747, "Marex Group PLC"))
    out = run("large_holders", company="x")["datasets"]
    assert not out["current"]["rows"] and len(out["history"]["rows"]) == 4


def test_events_from_items(run, listed):
    listed(Fake(1, "8-K", "2025-05-01", period="2025-05-01", items="2.02,9.01"))
    found = rows(run("events", company="x", items="2.02"))
    assert [(r["item"], r["event"]) for r in found] == [("2.02", "Results of operations (earnings)")]


def test_form_d(run, listed):
    listed(Fake(1, "D/A", "2017-04-01", read("data/D.Shepards.xml")))
    row = rows(run("offerings", company="x")["datasets"]["exempt"])[0]
    assert (row["offered"], row["sold"], row["remaining"]) == (8000000, 5725051, 2274949)
    assert (row["investors"], row["indefinite"]) == (13, False)


def test_earnings_release_from_a_recorded_submission(run, listed):
    from edgar import Filing

    filing = Filing.from_sgml(REC / "data/sgml/0001213900-25-032135.txt")
    fake = Fake(1, "8-K", "2025-04-15", items="2.02,9.01", attachments=filing.attachments)
    listed(fake)
    out = run("earnings", company="x")["datasets"]
    assert rows(out["releases"])[0]["tables"] >= 1
    total = [r for r in rows(out["figures"]) if r["line"] == "Total" and r["amount"] == 702000]
    assert total


def test_tender_and_letters(run, listed):
    page = read("tests/data/tender_offers/sc14d9_moody_national_reit_ii_reject.htm")
    offer = Fake(1, "SC 14D9", "2024-01-05")
    offer.html = lambda: page
    listed(offer, Fake(2, "UPLOAD", "2024-02-01"), Fake(3, "CORRESP", "2024-02-02"))
    assert rows(run("tender_offers", company="x"))[0]["recommendation"] == "reject"
    assert [r["from"] for r in rows(run("correspondence", company="x"))] == ["SEC staff", "Apple Inc."]


class Xbrl:
    def __init__(self, facts):
        import pandas as pd

        self.facts = SimpleNamespace(to_dataframe=lambda: pd.DataFrame(facts))


def _fact(concept, value, end="2025-09-27", number=None, person=None):
    return {"concept": concept, "value": value, "numeric_value": number, "period_end": end,
            "dim_ecd_IndividualAxis": person}


def test_auditor_and_proxy(run, listed):
    def annual(number, year, firm, ident):
        filing = Fake(number, "10-K", f"{year}-11-01", period=f"{year}-09-28")
        filing.xbrl = lambda: Xbrl([_fact("dei:AuditorName", firm), _fact("dei:AuditorFirmId", ident)])
        return filing

    proxy = Fake(9, "DEF 14A", "2026-01-09")
    proxy.xbrl = lambda: Xbrl([
        _fact("ecd:PeoTotalCompAmt", "74000000", number=74000000),
        _fact("ecd:PeoTotalCompAmt", "1", number=1, person="x:Other"),
    ])
    proxy.text = lambda: ""
    listed(annual(1, 2025, "Ernst & Young LLP", "42"), annual(2, 2024, "KPMG LLP", "185"), proxy)
    found = rows(run("auditor", company="x"))
    assert [(r["pcaob_id"], r["changed"], r["icfr"]) for r in found] == [(42, True, None), (185, None, None)]
    pay = rows(run("proxy", company="x")["datasets"]["pay_vs_performance"])
    assert [(r["year_end"], r["ceo_total"]) for r in pay] == [("2025-09-27", 74000000)]


def test_filings_are_chosen_from_the_submissions(run, web, monkeypatch):
    from rustbar_edgar import company as companies

    web.answer("/submissions/CIK0000320193.json", "submissions-aapl.json")
    monkeypatch.setattr(companies, "_ticker_cik", lambda text: 320193)
    table = run("events", company="AAPL", limit=5)
    found = rows(table)
    assert found and {r["form"].split("/")[0] for r in found} == {"8-K"}
    assert all(r["event"] and r["filed"] for r in found)
    assert len({r["accession"] for r in found}) == 5 and table["warnings"]
    dated = rows(run("events", company="AAPL", start_date="2026-01-01", end_date="2026-06-30"))
    assert dated and all("2026-01-01" <= r["filed"] <= "2026-06-30" for r in dated)
    assert not any("www.sec.gov" in url for url in web.requested)
