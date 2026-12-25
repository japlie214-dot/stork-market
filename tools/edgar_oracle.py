"""Reference figures straight from SEC's companyfacts, for judging the EDGAR service.

Shares no code with rustbar_edgar and does not use edgartools, so a fault in
either cannot hide here. For each filer it takes facts by their own dates
(never SEC's fy/fp), the latest filing winning, and prints annual figures.

    python tools/edgar_oracle.py OUT.json [TICKER ...]
"""
import gzip, json, sys, time, urllib.request
from datetime import date

UA = {"User-Agent": "RustBar Desktop", "Accept-Encoding": "gzip"}
# CIKs, so that only data.sec.gov is asked.
FILERS = {"AAPL": 320193, "MSFT": 789019, "NVDA": 1045810, "WMT": 104169, "JPM": 19617, "BRK-B": 1067983,
          "O": 726728, "TSM": 1046179, "SAP": 1000184, "GOOGL": 1652044, "KO": 21344, "GE": 40545,
          "COST": 909832, "XOM": 34088, "PLTR": 1321655}
FLOW = {
    "revenue": ["RevenueFromContractWithCustomerExcludingAssessedTax", "Revenues", "SalesRevenueNet",
                "RevenueFromContractWithCustomerIncludingAssessedTax", "Revenue"],
    "net_income": ["NetIncomeLoss", "ProfitLossAttributableToOwnersOfParent", "ProfitLoss"],
    "operating_cash_flow": ["NetCashProvidedByUsedInOperatingActivities", "CashFlowsFromUsedInOperatingActivities"],
    "eps_diluted": ["EarningsPerShareDiluted", "DilutedEarningsLossPerShare"],
}
STOCK = {
    "total_assets": ["Assets"],
    "total_liabilities": ["Liabilities"],
    "stockholders_equity": ["StockholdersEquity", "EquityAttributableToOwnersOfParent"],
}


def get(url):
    time.sleep(1.5)
    with urllib.request.urlopen(urllib.request.Request(url, headers=UA), timeout=40) as r:
        raw = r.read()
    return json.loads(gzip.decompress(raw) if raw[:2] == b"\x1f\x8b" else raw)


def candidates(facts, tags, flow):
    """{period end: {tag: (value, unit, filed, accession)}}, the latest filing of each fact."""
    out = {}
    for tag in tags:
        for space in ("us-gaap", "ifrs-full"):
            for unit, rows in facts.get(space, {}).get(tag, {}).get("units", {}).items():
                for f in rows:
                    if f["form"].split("/")[0] not in ("10-K", "20-F", "40-F", "10-KT"):
                        continue
                    if flow:
                        days = (date.fromisoformat(f["end"]) - date.fromisoformat(f["start"])).days + 1
                        if not 350 <= days <= 380:
                            continue
                    slot = out.setdefault(f["end"], {})
                    old = slot.get((tag, unit))
                    if old is None or f["filed"] > old[2]:
                        slot[(tag, unit)] = (f["val"], unit, f["filed"], f["accn"])
    return out


def main():
    out, tickers = sys.argv[1], sys.argv[2:] or list(FILERS)
    ciks = FILERS
    result = {}
    for t in tickers:
        try:
            doc = get(f"https://data.sec.gov/api/xbrl/companyfacts/CIK{ciks[t]:010d}.json")
        except Exception as e:
            print(f"{t}: {e}")
            continue
        figures = {}
        for name, tags in {**FLOW, **STOCK}.items():
            per = candidates(doc["facts"], tags, name in FLOW)
            # Every tag's value is kept: where a filer reports two of them the
            # reader decides, this script does not guess.
            figures[name] = {end: {f"{tag} [{u}]": list(v) for (tag, u), v in s.items()} for end, s in sorted(per.items())[-6:]}
        result[t] = {"name": doc["entityName"], "cik": f"{ciks[t]:010d}", "figures": figures}
        last = {n: next(iter(v[max(v)].values()))[0] if v else None for n, v in figures.items()}
        print(t, max(figures["net_income"], default="-"), json.dumps(last))
    json.dump(result, open(out, "w"), indent=1)


main()
