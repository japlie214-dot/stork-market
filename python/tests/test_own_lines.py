"""Capital spending under names of a company's own."""

from datetime import date
from types import SimpleNamespace

import pytest

from rustbar_edgar.clean import own_lines
from rustbar_edgar.clean.own_lines import OwnLine, buys_assets, capital_spending, proven

Y = {n: (date(n, 1, 1), date(n, 12, 31)) for n in range(2020, 2026)}


def _line(concept, label="", **years):
    return OwnLine(concept, label or concept, {Y[int(k[1:])]: v for k, v in years.items()}, "USD")


@pytest.mark.parametrize("concept", [
    "tm:PurchaseOfPropertyPlantAndEquipmentExcludingEquipmentLeasedToOthersClassifiedAsInvestingActivities",
    "infy:PurchaseOfPropertyPlantAndEquipmentAndIntangiblesClassifiedAsInvestingActivities",
    "baba:PaymentsToAcquireLandUseRightsPropertyAndEquipment", "shel:CashOutflowForTotalCashCapitalExpenditure",
    "nee:CapitalExpendituresOfFPL", "nee:IndependentPowerInvestments",
    "ry:PurchaseSaleOfPremisesAndEquipmentIntangibleAssetsOtherThanGoodwillAndOther",
])
def test_what_buys_assets(concept):
    assert buys_assets(concept, "")


@pytest.mark.parametrize("concept", [
    "tm:PurchaseOfEquipmentLeasedToOthersClassifiedAsInvestingActivities",
    "us-gaap:PaymentsToAcquireEquipmentOnLease", "us-gaap:ProceedsFromSaleOfPropertyPlantAndEquipment",
    "us-gaap:PaymentsToAcquireBusinessesNetOfCashAcquired", "infy:PurchaseOfQuotedDebtSecurities",
    "us-gaap:PaymentsToAcquireRealEstateAndRealEstateJointVentures", "met:NetChangeInOtherInvestedAssets",
    "us-gaap:CapitalExpendituresIncurredButNotYetPaid", "baba:PaymentsToAcquireInvestmentsAndOtherAssets",
])
def test_what_does_not(concept):
    assert not buys_assets(concept, "")


def test_a_year_both_names_have_decides():
    lines = [_line("x:PurchaseOfEquipmentForOwnUse", y2022=70, y2021=60),
             _line("x:PurchaseOfEquipmentLeasedToOthers", y2022=30, y2021=25),
             _line("x:PurchaseOfSecurities", y2022=10, y2021=15)]
    assert [x.spent[Y[2022]] for x in proven(lines, {Y[2021]: 85})] == [70, 30]
    assert [x.concept for x in capital_spending(lines, {Y[2021]: 60})] == ["x:PurchaseOfEquipmentForOwnUse"]
    # Another line may give the sum by chance: it buys no equipment.
    assert proven(lines, {Y[2021]: 15}) is None
    assert proven(lines, {Y[2020]: 85}) is None


def test_the_investing_section_by_the_filings_own_arithmetic():
    total = "us-gaap_NetCashProvidedByUsedInInvestingActivities"
    node = lambda weight, *children: SimpleNamespace(weight=weight, children=list(children))  # noqa: E731
    tree = SimpleNamespace(all_nodes={total: node(1.0, "x_CapitalExpenditure", "x_SaleOfPlant"),
                                      "x_CapitalExpenditure": node(-1.0), "x_SaleOfPlant": node(1.0)})
    period = {"startDate": "2025-01-01", "endDate": "2025-12-31"}
    context = lambda **dims: SimpleNamespace(period=period, dimensions=dims)  # noqa: E731
    fact = lambda name, value, where="c", unit="usd": SimpleNamespace(  # noqa: E731
        element_id=name, context_ref=where, numeric_value=value, unit_ref=unit)
    xbrl = SimpleNamespace(
        calculation_trees={"r": tree}, contexts={"c": context(), "part": context(segment="us")},
        units={"usd": "USD", "cny": "CNY"}, element_catalog={},
        _facts={i: f for i, f in enumerate([
            fact("x_CapitalExpenditure", 126), fact("x_CapitalExpenditure", 880, unit="cny"),
            fact("x_CapitalExpenditure", 5, "part"), fact("x_SaleOfPlant", 9), fact("x_Other", 1)])})
    lines = own_lines.investing_lines(xbrl, lambda unit: unit)
    assert {(x.concept, x.unit, x.spent[Y[2025]]) for x in lines} == {
        ("x:CapitalExpenditure", "USD", 126), ("x:CapitalExpenditure", "CNY", 880), ("x:SaleOfPlant", "USD", -9)}
    assert {x.concept for x in capital_spending(lines)} == {"x:CapitalExpenditure"}
