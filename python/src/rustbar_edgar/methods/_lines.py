"""The standard statement lines and the XBRL concepts behind each.

``tags`` are tiers: a lower tier is used only for periods no higher tier has.
Within a tier the concepts are synonyms: the latest filing wins, then the order
written. Bare names are us-gaap; ``ifrs:`` names are ifrs-full; ``own:`` is what
``clean.own_lines`` finds under names of the company's own.
"""

from __future__ import annotations

from dataclasses import dataclass


@dataclass(frozen=True)
class Line:
    key: str
    label: str
    tiers: tuple[tuple[str, ...], ...]
    #: money | shares | per_share
    type: str = "money"
    group: str = ""
    #: flow (additive), instant, average, per_share, or begin/end (balance at
    #: the start/end of a flow period).
    kind: str = "flow"

    @property
    def concepts(self) -> list[str]:
        return [full(tag) for tier in self.tiers for tag in tier]


def full(tag: str) -> str:
    if tag.startswith("own:"):
        return tag
    return f"ifrs-full:{tag[5:]}" if tag.startswith("ifrs:") else f"us-gaap:{tag}"


def _line(key: str, label: str, *tiers: str, **how: str) -> Line:
    return Line(key, label, tuple(tuple(t.split()) for t in tiers), **how)


INCOME = (
    _line("revenue", "Revenue",
          "Revenues RegulatedAndUnregulatedOperatingRevenue "
          "RevenueFromContractWithCustomerExcludingAssessedTax SalesRevenueNet "
          "RevenueFromContractWithCustomerIncludingAssessedTax RevenuesNetOfInterestExpense ifrs:Revenue",
          "ifrs:RevenueFromContractsWithCustomers SalesRevenueGoodsNet",
          "ifrs:RevenueFromSaleOfGoods ifrs:RevenueFromRenderingOfTelecommunicationServices "
          "ifrs:RevenueAndOperatingIncome"),
    _line("cost_of_revenue", "Cost of revenue",
          "CostOfRevenue CostOfGoodsAndServicesSold CostOfGoodsSold ifrs:CostOfSales"),
    _line("gross_profit", "Gross profit", "GrossProfit ifrs:GrossProfit"),
    _line("research_and_development", "Research and development",
          "ResearchAndDevelopmentExpense ifrs:ResearchAndDevelopmentExpense",
          "ResearchAndDevelopmentExpenseExcludingAcquiredInProcessCost", group="Operating expenses"),
    _line("sga", "Selling, general and administrative",
          "SellingGeneralAndAdministrativeExpense ifrs:SellingGeneralAndAdministrativeExpense",
          group="Operating expenses"),
    _line("selling_and_marketing", "Selling and marketing",
          "SellingAndMarketingExpense ifrs:SalesAndMarketingExpense ifrs:DistributionCosts",
          group="Operating expenses"),
    _line("general_and_administrative", "General and administrative",
          "GeneralAndAdministrativeExpense ifrs:AdministrativeExpense", group="Operating expenses"),
    _line("operating_expenses", "Operating expenses", "OperatingExpenses", group="Operating expenses"),
    _line("costs_and_expenses", "Total costs and expenses", "CostsAndExpenses BenefitsLossesAndExpenses",
          group="Operating expenses"),
    _line("net_interest_income", "Net interest income", "InterestIncomeExpenseNet", group="Banking"),
    _line("noninterest_income", "Noninterest income", "NoninterestIncome", group="Banking"),
    _line("noninterest_expense", "Noninterest expense", "NoninterestExpense", group="Banking"),
    _line("provision_for_credit_losses", "Provision for credit losses",
          "ProvisionForLoanLeaseAndOtherLosses ProvisionForCreditLosses ProvisionForLoanAndLeaseLosses",
          group="Banking"),
    _line("operating_income", "Operating income",
          "OperatingIncomeLoss ifrs:ProfitLossFromOperatingActivities", group="Profit"),
    _line("interest_expense", "Interest expense",
          "InterestExpense InterestExpenseNonoperating InterestAndDebtExpense ifrs:FinanceCosts",
          "InterestExpenseDebt", group="Profit"),
    _line("nonoperating_income", "Other income (expense)",
          "NonoperatingIncomeExpense", "OtherNonoperatingIncomeExpense", group="Profit"),
    _line("pretax_income", "Income before taxes",
          "IncomeLossFromContinuingOperationsBeforeIncomeTaxesExtraordinaryItemsNoncontrollingInterest "
          "IncomeLossFromContinuingOperationsBeforeIncomeTaxesMinorityInterestAndIncomeLossFromEquityMethodInvestments "
          "ifrs:ProfitLossBeforeTax", group="Profit"),
    _line("income_tax", "Income tax expense",
          "IncomeTaxExpenseBenefit ifrs:IncomeTaxExpenseContinuingOperations", group="Profit"),
    _line("net_income_incl_nci", "Net income including noncontrolling interests",
          "ProfitLoss ifrs:ProfitLoss", group="Profit"),
    _line("net_income_nci", "Net income to noncontrolling interests",
          "NetIncomeLossAttributableToNoncontrollingInterest ifrs:ProfitLossAttributableToNoncontrollingInterests", group="Profit"),
    _line("net_income", "Net income",
          "NetIncomeLoss ifrs:ProfitLossAttributableToOwnersOfParent", "ProfitLoss ifrs:ProfitLoss", group="Profit"),
    _line("net_income_common", "Net income to common shareholders",
          "NetIncomeLossAvailableToCommonStockholdersBasic", group="Profit"),
    _line("eps_basic", "EPS, basic",
          "EarningsPerShareBasic ifrs:BasicEarningsLossPerShare", "EarningsPerShareBasicAndDiluted",
          type="per_share", kind="per_share", group="Per share"),
    _line("eps_diluted", "EPS, diluted",
          "EarningsPerShareDiluted ifrs:DilutedEarningsLossPerShare", "EarningsPerShareBasicAndDiluted",
          type="per_share", kind="per_share", group="Per share"),
    _line("dividends_per_share", "Dividends per share",
          "CommonStockDividendsPerShareDeclared", "CommonStockDividendsPerShareCashPaid",
          type="per_share", kind="per_share", group="Per share"),
    _line("shares_basic", "Weighted average shares, basic",
          "WeightedAverageNumberOfSharesOutstandingBasic ifrs:WeightedAverageShares",
          type="shares", kind="average", group="Per share"),
    _line("shares_diluted", "Weighted average shares, diluted",
          "WeightedAverageNumberOfDilutedSharesOutstanding ifrs:AdjustedWeightedAverageShares",
          type="shares", kind="average", group="Per share"),
)


def _stock(key: str, label: str, *tiers: str, **how: str) -> Line:
    return _line(key, label, *tiers, **{"kind": "instant", **how})


BALANCE = (
    _stock("cash", "Cash and equivalents",
           "CashAndCashEquivalentsAtCarryingValue CashAndDueFromBanks ifrs:CashAndCashEquivalents",
           "CashCashEquivalentsRestrictedCashAndRestrictedCashEquivalents",
           group="Assets"),
    _stock("short_term_investments", "Short-term investments",
           "ShortTermInvestments MarketableSecuritiesCurrent",
           "AvailableForSaleSecuritiesDebtSecuritiesCurrent", group="Assets"),
    _stock("receivables", "Accounts receivable",
           "AccountsReceivableNetCurrent ReceivablesNetCurrent ifrs:TradeAndOtherCurrentReceivables",
           "PremiumsAndOtherReceivablesNet PremiumsReceivableAtCarryingValue",
           "AccountsNotesAndLoansReceivableNetCurrent AccountsReceivableNet ifrs:CurrentTradeReceivables",
           group="Assets"),
    _stock("inventory", "Inventory", "InventoryNet ifrs:Inventories",
           "InventoryNetOfAllowancesCustomerAdvancesAndProgressBillings", group="Assets"),
    _stock("total_current_assets", "Total current assets", "AssetsCurrent ifrs:CurrentAssets",
           group="Assets"),
    _stock("ppe", "Property, plant and equipment",
           "PropertyPlantAndEquipmentNet ifrs:PropertyPlantAndEquipment",
           "PropertyPlantAndEquipmentAndFinanceLeaseRightOfUseAssetAfterAccumulatedDepreciationAndAmortization",
           group="Assets"),
    _stock("goodwill", "Goodwill", "Goodwill ifrs:Goodwill", group="Assets"),
    _stock("intangibles", "Intangible assets",
           "IntangibleAssetsNetExcludingGoodwill ifrs:IntangibleAssetsOtherThanGoodwill",
           "FiniteLivedIntangibleAssetsNet", group="Assets"),
    _stock("long_term_investments", "Long-term investments",
           "LongTermInvestments MarketableSecuritiesNoncurrent", group="Assets"),
    _stock("total_assets", "Total assets", "Assets ifrs:Assets", group="Assets"),
    _stock("accounts_payable", "Accounts payable",
           "AccountsPayableCurrent ifrs:TradeAndOtherCurrentPayables",
           "AccountsPayableTradeCurrent AccountsPayableCurrentAndNoncurrent "
           "ifrs:TradeAndOtherCurrentPayablesToTradeSuppliers ifrs:TradeAndOtherPayablesToTradeSuppliers",
           group="Liabilities"),
    # Many give payables only together with accruals: not the same figure.
    _stock("payables_and_accrued", "Accounts payable and accrued liabilities",
           "AccountsPayableAndAccruedLiabilitiesCurrent AccountsPayableAndAccruedLiabilitiesCurrentAndNoncurrent",
           group="Liabilities"),
    _stock("deferred_revenue", "Deferred revenue, current",
           "ContractWithCustomerLiabilityCurrent DeferredRevenueCurrent", group="Liabilities"),
    _stock("short_term_borrowings", "Short-term borrowings", "ShortTermBorrowings ifrs:ShorttermBorrowings",
           "CommercialPaper",
           group="Liabilities"),
    _stock("current_long_term_debt", "Current portion of long-term debt",
           "LongTermDebtCurrent LongTermDebtAndCapitalLeaseObligationsCurrent ifrs:CurrentPortionOfLongtermBorrowings",
           group="Liabilities"),
    _stock("total_current_liabilities", "Total current liabilities",
           "LiabilitiesCurrent ifrs:CurrentLiabilities", group="Liabilities"),
    _stock("long_term_debt", "Long-term debt, noncurrent",
           "LongTermDebtNoncurrent LongTermDebtAndCapitalLeaseObligations ifrs:NoncurrentPortionOfNoncurrentBorrowings",
           group="Liabilities"),
    # IFRS: only Borrowings is the whole of it. LongtermBorrowings can leave out
    # the bonds, as TSMC's does (32 billion beside 927 billion of bonds).
    _stock("debt_reported_total", "Long-term debt including current portion",
           "LongTermDebt LongTermDebtAndCapitalLeaseObligationsIncludingCurrentMaturities ifrs:Borrowings",
           group="Liabilities"),
    # Parts total debt is made of where the lines above do not give it.
    _stock("debt_combined", "Debt, long-term and short-term", "DebtLongtermAndShorttermCombinedAmount DebtAndCapitalLeaseObligations"),
    _stock("commercial_paper", "Commercial paper", "CommercialPaper"),
    _stock("other_short_term_borrowings", "Other short-term borrowings", "OtherShortTermBorrowings"),
    _stock("bonds_noncurrent", "Bonds, noncurrent", "ifrs:NoncurrentPortionOfNoncurrentBondsIssued"),
    _stock("bonds_current", "Bonds, current", "ifrs:CurrentBondsIssuedAndCurrentPortionOfNoncurrentBondsIssued"),
    _stock("borrowings_noncurrent", "Long-term borrowings", "ifrs:LongtermBorrowings"),
    _stock("deposits", "Deposits", "Deposits", group="Liabilities"),
    _stock("total_liabilities", "Total liabilities", "Liabilities ifrs:Liabilities", group="Liabilities"),
    _stock("temporary_equity", "Temporary (mezzanine) equity",
           "TemporaryEquityCarryingAmountIncludingPortionAttributableToNoncontrollingInterests",
           group="Equity"),
    _stock("temporary_equity_parent", "Redeemable stock",
           "TemporaryEquityCarryingAmountAttributableToParent", group="Equity"),
    _stock("redeemable_nci", "Redeemable noncontrolling interest",
           "RedeemableNoncontrollingInterestEquityCarryingAmount",
           "RedeemableNoncontrollingInterestEquityCommonCarryingAmount",
           "RedeemableNoncontrollingInterestEquityOtherCarryingAmount", group="Equity"),
    _stock("common_stock", "Common stock and paid-in capital",
           "CommonStocksIncludingAdditionalPaidInCapital", "CommonStockValue ifrs:IssuedCapital",
           group="Equity"),
    _stock("retained_earnings", "Retained earnings",
           "RetainedEarningsAccumulatedDeficit ifrs:RetainedEarnings", group="Equity"),
    _stock("aoci", "Accumulated other comprehensive income",
           "AccumulatedOtherComprehensiveIncomeLossNetOfTax", group="Equity"),
    _stock("treasury_stock", "Treasury stock", "TreasuryStockValue TreasuryStockCommonValue",
           group="Equity"),
    _stock("stockholders_equity", "Shareholders' equity",
           "StockholdersEquity ifrs:EquityAttributableToOwnersOfParent", group="Equity"),
    _stock("minority_interest", "Noncontrolling interests",
           "MinorityInterest ifrs:NoncontrollingInterests", group="Equity"),
    _stock("total_equity", "Total equity",
           "StockholdersEquityIncludingPortionAttributableToNoncontrollingInterest ifrs:Equity",
           group="Equity"),
    _stock("total_liabilities_and_equity", "Total liabilities and equity",
           "LiabilitiesAndStockholdersEquity ifrs:EquityAndLiabilities", group="Equity"),
    _stock("shares_outstanding", "Shares outstanding", "CommonStockSharesOutstanding",
           type="shares", group="Equity"),
)

_CASH_BALANCE = (
    "CashCashEquivalentsRestrictedCashAndRestrictedCashEquivalents",
    "CashCashEquivalentsRestrictedCashAndRestrictedCashEquivalentsIncludingDisposalGroupAndDiscontinuedOperations",
    "CashAndCashEquivalentsAtCarryingValue ifrs:CashAndCashEquivalents",
)

CASH_FLOW = (
    _line("net_income", "Net income", "ProfitLoss ifrs:ProfitLoss", "NetIncomeLoss", group="Operating"),
    _line("depreciation_amortization", "Depreciation and amortization",
          "DepreciationDepletionAndAmortization DepreciationAmortizationAndAccretionNet "
          "DepreciationAndAmortization ifrs:AdjustmentsForDepreciationAndAmortisationExpense "
          "ifrs:DepreciationAndAmortisationExpense", "Depreciation", group="Operating"),
    _line("share_based_compensation", "Share-based compensation",
          "ShareBasedCompensation ifrs:AdjustmentsForSharebasedPayments", group="Operating"),
    _line("deferred_taxes", "Deferred income taxes",
          "DeferredIncomeTaxExpenseBenefit DeferredIncomeTaxesAndTaxCredits", group="Operating"),
    _line("increase_receivables", "Increase in receivables",
          "IncreaseDecreaseInAccountsReceivable IncreaseDecreaseInReceivables", group="Operating"),
    _line("increase_inventory", "Increase in inventory", "IncreaseDecreaseInInventories",
          group="Operating"),
    _line("increase_payables", "Increase in accounts payable", "IncreaseDecreaseInAccountsPayable",
          group="Operating"),
    _line("operating_cash_flow", "Cash from operations",
          "NetCashProvidedByUsedInOperatingActivities ifrs:CashFlowsFromUsedInOperatingActivities",
          "NetCashProvidedByUsedInOperatingActivitiesContinuingOperations", group="Operating"),
    _line("capital_expenditures", "Capital expenditures",
          "PaymentsToAcquirePropertyPlantAndEquipment PaymentsToAcquireProductiveAssets "
          "ifrs:PurchaseOfPropertyPlantAndEquipmentClassifiedAsInvestingActivities",
          "ifrs:PurchaseOfPropertyPlantAndEquipmentIntangibleAssetsOtherThanGoodwill"
          "InvestmentPropertyAndOtherNoncurrentAssets",
          "PaymentsToAcquireOtherProductiveAssets", "own:CapitalExpenditures", group="Investing"),
    _line("acquisitions", "Acquisitions, net of cash",
          "PaymentsToAcquireBusinessesNetOfCashAcquired", group="Investing"),
    _line("purchases_of_investments", "Purchases of investments",
          "PaymentsToAcquireInvestments", "PaymentsToAcquireMarketableSecurities",
          "PaymentsToAcquireAvailableForSaleSecuritiesDebt", group="Investing"),
    _line("investing_cash_flow", "Cash from investing",
          "NetCashProvidedByUsedInInvestingActivities ifrs:CashFlowsFromUsedInInvestingActivities",
          "NetCashProvidedByUsedInInvestingActivitiesContinuingOperations", group="Investing"),
    _line("dividends_paid", "Dividends paid",
          "PaymentsOfDividends ifrs:DividendsPaidClassifiedAsFinancingActivities",
          "PaymentsOfDividendsCommonStock", group="Financing"),
    _line("share_buybacks", "Share buybacks",
          "PaymentsForRepurchaseOfCommonStock ifrs:PaymentsToAcquireOrRedeemEntitysShares",
          group="Financing"),
    _line("debt_issued", "Long-term debt issued", "ProceedsFromIssuanceOfLongTermDebt",
          group="Financing"),
    _line("debt_repaid", "Long-term debt repaid", "RepaymentsOfLongTermDebt", group="Financing"),
    _line("financing_cash_flow", "Cash from financing",
          "NetCashProvidedByUsedInFinancingActivities ifrs:CashFlowsFromUsedInFinancingActivities",
          "NetCashProvidedByUsedInFinancingActivitiesContinuingOperations", group="Financing"),
    _line("fx_effect", "Exchange rate effect",
          "EffectOfExchangeRateOnCashCashEquivalentsRestrictedCashAndRestrictedCashEquivalents "
          "EffectOfExchangeRateOnCashAndCashEquivalents ifrs:EffectOfExchangeRateChangesOnCashAndCashEquivalents",
          "EffectOfExchangeRateOnCashCashEquivalentsRestrictedCashAndRestrictedCashEquivalentsIncludingDisposalGroupAndDiscontinuedOperations "
          "EffectOfExchangeRateOnCashCashEquivalentsRestrictedCashAndRestrictedCashEquivalentsDisposalGroupIncludingDiscontinuedOperations",
          group="Cash"),
    _line("net_change_in_cash", "Net change in cash",
          "CashCashEquivalentsRestrictedCashAndRestrictedCashEquivalentsPeriodIncreaseDecreaseIncludingExchangeRateEffect "
          "CashAndCashEquivalentsPeriodIncreaseDecrease ifrs:IncreaseDecreaseInCashAndCashEquivalents",
          group="Cash"),
    _line("cash_beginning", "Cash at beginning", *_CASH_BALANCE, kind="begin", group="Cash"),
    _line("cash_end", "Cash at end", *_CASH_BALANCE, kind="end", group="Cash"),
)

_OCI = "OtherComprehensiveIncomeLossNetOfTaxPortionAttributableToParent", \
    "OtherComprehensiveIncomeLossNetOfTax ifrs:OtherComprehensiveIncome"

EQUITY = (
    _line("beginning_equity", "Equity at beginning",
          "StockholdersEquity ifrs:EquityAttributableToOwnersOfParent", kind="begin"),
    _line("net_income", "Net income",
          "NetIncomeLoss ifrs:ProfitLossAttributableToOwnersOfParent", "ProfitLoss ifrs:ProfitLoss"),
    _line("other_comprehensive_income", "Other comprehensive income", *_OCI),
    _line("dividends", "Dividends",
          "DividendsCommonStockCash DividendsCommonStock",
          "Dividends ifrs:DividendsRecognisedAsDistributionsToOwnersOfParent ifrs:DividendsPaid"),
    _line("share_buybacks", "Shares repurchased",
          "StockRepurchasedAndRetiredDuringPeriodValue StockRepurchasedDuringPeriodValue "
          "TreasuryStockValueAcquiredCostMethod ifrs:PurchaseOfTreasuryShares"),
    _line("stock_issued", "Stock issued",
          "StockIssuedDuringPeriodValueNewIssues", "StockIssuedDuringPeriodValueShareBasedCompensation"),
    _line("share_based_compensation", "Share-based compensation",
          "AdjustmentsToAdditionalPaidInCapitalSharebasedCompensationRequisiteServicePeriodRecognitionValue "
          "ShareBasedCompensation"),
    _line("ending_equity", "Equity at end",
          "StockholdersEquity ifrs:EquityAttributableToOwnersOfParent", kind="end"),
)

COMPREHENSIVE = (
    _line("net_income", "Net income including noncontrolling interests",
          "ProfitLoss ifrs:ProfitLoss", "NetIncomeLoss"),
    _line("foreign_currency", "Foreign currency translation",
          "OtherComprehensiveIncomeLossForeignCurrencyTransactionAndTranslationAdjustmentNetOfTax "
          "OtherComprehensiveIncomeForeignCurrencyTransactionAndTranslationGainLossArisingDuringPeriodNetOfTax"),
    _line("securities", "Securities gains and losses",
          "OtherComprehensiveIncomeLossAvailableForSaleSecuritiesAdjustmentNetOfTax"),
    _line("hedges", "Cash flow hedges",
          "OtherComprehensiveIncomeLossCashFlowHedgeGainLossAfterReclassificationAndTax "
          "OtherComprehensiveIncomeLossDerivativeInstrumentGainLossafterReclassificationandTax"),
    _line("pension", "Pension and postretirement",
          "OtherComprehensiveIncomeLossPensionAndOtherPostretirementBenefitPlansAdjustmentNetOfTax"),
    _line("other_comprehensive_income", "Other comprehensive income",
          "OtherComprehensiveIncomeLossNetOfTax ifrs:OtherComprehensiveIncome",
          "OtherComprehensiveIncomeLossNetOfTaxPortionAttributableToParent"),
    _line("comprehensive_income", "Comprehensive income including noncontrolling interests",
          "ComprehensiveIncomeNetOfTaxIncludingPortionAttributableToNoncontrollingInterest ifrs:ComprehensiveIncome"),
    _line("comprehensive_income_nci", "Comprehensive income to noncontrolling interests",
          "ComprehensiveIncomeNetOfTaxAttributableToNoncontrollingInterest "
          "ifrs:ComprehensiveIncomeAttributableToNoncontrollingInterests"),
    _line("comprehensive_income_parent", "Comprehensive income to shareholders",
          "ComprehensiveIncomeNetOfTax ifrs:ComprehensiveIncomeAttributableToOwnersOfParent"),
)

STATEMENTS = {
    "income": ("income_statement", "Income statement", INCOME),
    "balance": ("balance_sheet", "Balance sheet", BALANCE),
    "cash_flow": ("cash_flow_statement", "Cash flow statement", CASH_FLOW),
    "equity": ("equity_statement", "Statement of equity", EQUITY),
    "comprehensive": ("comprehensive_income", "Comprehensive income", COMPREHENSIVE),
}
