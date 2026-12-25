"""Who owns it: insiders (3, 4, 5), planned sales (144), 13F, 13D and 13G."""

from __future__ import annotations

import xml.etree.ElementTree as ET
from collections.abc import Iterable
from typing import Any

from rustbar_edgar import cache, filings as provenance
from rustbar_edgar.clean import amendments, names, scale, values
from rustbar_edgar.context import Context
from rustbar_edgar.dataset import Column, Dataset, datasets
from rustbar_edgar.errors import no_data
from rustbar_edgar.methods import _docs
from rustbar_edgar.registry import Param, method

_COMPANY = Param("company", "company", required=True, description="ticker, CIK or name")


def _limit(default: int, most: int) -> Param:
    return Param("limit", "int", default=default, minimum=1, maximum=most,
                 description="filings to read, newest first")


# --- insiders --------------------------------------------------------------

CODES = {
    "P": "Open-market or private purchase",
    "S": "Open-market or private sale",
    "A": "Grant or award from the company",
    "D": "Sold or returned to the company",
    "F": "Shares withheld or delivered to pay tax or exercise price",
    "M": "Exercise or conversion of a derivative",
    "C": "Conversion of a derivative",
    "X": "Exercise of an in-the-money derivative",
    "O": "Exercise of an out-of-the-money derivative",
    "E": "Expiration of a short derivative position",
    "H": "Expiration of a long derivative position",
    "G": "Gift",
    "W": "Inheritance or will",
    "I": "Discretionary plan transaction",
    "J": "Other (see footnotes)",
    "K": "Equity swap or similar",
    "L": "Small acquisition",
    "U": "Shares tendered in a change of control",
    "V": "Reported early (voluntary)",
    "Z": "Deposit into or withdrawal from a voting trust",
}


def _text(node: ET.Element | None, path: str) -> str | None:
    found = node.find(path) if node is not None else None
    if found is None:
        return None
    value = found.find("value")
    return values.clean_text((value if value is not None else found).text)


def parse_ownership(xml: str) -> dict[str, Any]:
    """An ownership document (Forms 3, 4, 5) as plain records."""
    root = ET.fromstring(xml.strip())
    notes = {
        n.get("id"): values.clean_text("".join(n.itertext()))
        for n in root.iter("footnote")
    }
    owners, roles, titles = [], [], []
    for owner in root.findall("reportingOwner"):
        owners.append([
            names.cik10(_text(owner, "reportingOwnerId/rptOwnerCik")),
            names.person_name(_text(owner, "reportingOwnerId/rptOwnerName")),
        ])
        link = owner.find("reportingOwnerRelationship")
        for tag, word in (("isDirector", "Director"), ("isOfficer", "Officer"),
                          ("isTenPercentOwner", "10% owner"), ("isOther", "Other")):
            if values.parse_bool(_text(link, tag)) and word not in roles:
                roles.append(word)
        for tag in ("officerTitle", "otherText"):
            title = _text(link, tag)
            if title and title not in titles:
                titles.append(title)

    lines = []
    for derivative, table in ((False, "nonDerivativeTable"), (True, "derivativeTable")):
        for entry in root.find(table) if root.find(table) is not None else []:
            ids = dict.fromkeys(f.get("id") for f in entry.iter("footnoteId"))
            code = _text(entry, "transactionCoding/transactionCode")
            lines.append({
                "derivative": derivative,
                "holding": entry.tag.endswith("Holding"),
                "security": _text(entry, "securityTitle"),
                "date": values.parse_date(_text(entry, "transactionDate")),
                "code": code.upper() if code else None,
                "shares": values.parse_number(_text(entry, "transactionAmounts/transactionShares")),
                "price": values.parse_number(
                    _text(entry, "transactionAmounts/transactionPricePerShare")),
                "total": values.parse_number(
                    _text(entry, "transactionAmounts/transactionTotalValue")),
                "side": _text(entry, "transactionAmounts/transactionAcquiredDisposedCode"),
                "after": values.parse_number(
                    _text(entry, "postTransactionAmounts/sharesOwnedFollowingTransaction")),
                "ownership": _text(entry, "ownershipNature/directOrIndirectOwnership"),
                "nature": _text(entry, "ownershipNature/natureOfOwnership"),
                "exercise_price": values.parse_number(_text(entry, "conversionOrExercisePrice")),
                "exercisable": values.parse_date(_text(entry, "exerciseDate")),
                "expires": values.parse_date(_text(entry, "expirationDate")),
                "underlying": _text(entry, "underlyingSecurity/underlyingSecurityTitle"),
                "underlying_shares": values.parse_number(
                    _text(entry, "underlyingSecurity/underlyingSecurityShares")),
                "footnotes": " ".join(notes[i] for i in ids if notes.get(i)) or None,
            })
    return {
        "issuer_cik": names.cik10(_text(root, "issuer/issuerCik")),
        "owners": owners,
        "roles": ", ".join(roles) or None,
        "title": "; ".join(titles) or None,
        "plan": values.parse_bool(_text(root, "aff10b5One")),
        "lines": lines,
    }


def _insider_columns(derivative: bool) -> list[Column]:
    columns = [
        Column("date", "Date", "date"),
        Column("filed", "Filed", "date"),
        Column("form", "Form"),
        Column("insider", "Insider", description="joint filers together, once"),
        Column("insider_cik", "Insider CIK"),
        Column("relationship", "Relationship"),
        Column("officer_title", "Title"),
        Column("security", "Security"),
        Column("code", "Code"),
        Column("action", "What happened"),
        Column("direction", "Acquired or disposed"),
        Column("shares", "Shares", "shares"),
        Column("price", "Price", "per_share", unit="USD"),
        Column("value", "Value", "money", unit="USD"),
        Column("shares_after", "Owned after", "shares"),
        Column("ownership", "Held"),
        Column("nature", "Through"),
        Column("plan_10b5_1", "10b5-1 plan", "bool"),
        Column("footnotes", "Footnotes"),
        Column("accession", "Accession"),
    ]
    if derivative:
        columns[12:12] = [
            Column("exercise_price", "Exercise price", "per_share", unit="USD"),
            Column("exercisable", "Exercisable", "date"),
            Column("expires", "Expires", "date"),
            Column("underlying", "Underlying"),
            Column("underlying_shares", "Underlying shares", "shares"),
        ]
    return columns


@method(
    "insiders",
    title="Insider transactions",
    params=[_COMPANY, Param("start_date", "date"), Param("end_date", "date"), _limit(40, 200)],
    forms=["3", "4", "5"],
    cache=cache.LIST,
)
def insiders(ctx: Context, company: str, start_date: str | None, end_date: str | None,
             limit: int) -> dict[str, object]:
    owner, listed, more = _docs.company_filings(
        ctx, company, ["3", "4", "5"], limit=limit, start=start_date, end=end_date)
    tables = {
        "transactions": Dataset("insider_transactions", f"{owner['name']}: insider transactions",
                                _insider_columns(False), entity=owner, currency="USD"),
        "derivatives": Dataset("insider_derivatives", f"{owner['name']}: insider derivatives",
                               _insider_columns(True), entity=owner, currency="USD"),
        "holdings": Dataset(
            "insider_holdings", f"{owner['name']}: holdings reported without a transaction",
            _insider_columns(True), entity=owner, currency="USD"),
    }
    main = tables["transactions"]
    records: list[dict[str, Any]] = []
    for filing, parsed in _docs.read_each(
            ctx, listed, "ownership", lambda f: parse_ownership(_docs.xml_of(f)), main):
        # The company may itself be an insider of another issuer.
        if parsed["issuer_cik"] and parsed["issuer_cik"] != owner["cik"]:
            main.cleaned("other_issuer", 1, "filings about another company left out")
            continue
        for line in parsed["lines"]:
            records.append({**line, "filing": filing, "doc": parsed})

    def key(r: dict[str, Any]) -> tuple[Any, ...]:
        who = frozenset(cik or name for cik, name in r["doc"]["owners"])
        return who, r["date"], values.clean_text(r["security"]), r["derivative"], r["holding"]

    records, replaced = amendments.apply_amendments(
        records, key=key, accession=lambda r: r["filing"].accession_no,
        form=lambda r: r["filing"].form, filed=lambda r: values.to_date(r["filing"].filing_date))
    main.cleaned("amendments", replaced, "lines replaced by a later amendment")
    records.sort(key=lambda r: (r["date"] or "", str(r["filing"].filing_date)), reverse=True)

    for r in records:
        table = tables["holdings" if r["holding"] else
                       "derivatives" if r["derivative"] else "transactions"]
        doc, filing = r["doc"], r["filing"]
        if len(doc["owners"]) > 1:
            table.cleaned("joint_filers", 1, "one row per line, all owners named")
        value = r["total"]
        if value is None and r["shares"] is not None and r["price"] is not None:
            value = round(r["shares"] * r["price"], 2)
        row = {
            "date": r["date"], "filed": filing.filing_date, "form": filing.form,
            "insider": "; ".join(n for _, n in doc["owners"] if n),
            "insider_cik": "; ".join(c for c, _ in doc["owners"] if c),
            "relationship": doc["roles"], "officer_title": doc["title"],
            "security": r["security"], "code": r["code"],
            "action": CODES.get(r["code"], f"Code {r['code']}") if r["code"] else None,
            "direction": {"A": "Acquired", "D": "Disposed"}.get(r["side"]),
            "shares": r["shares"], "price": r["price"], "value": value,
            "shares_after": r["after"],
            "ownership": {"D": "Direct", "I": "Indirect"}.get(r["ownership"]),
            "nature": r["nature"], "plan_10b5_1": doc["plan"],
            "footnotes": r["footnotes"], "accession": filing.accession_no,
        }
        keys = table.column_keys()
        row.update({k: r[k] for k in ("exercise_price", "exercisable", "expires", "underlying",
                                      "underlying_shares") if k in keys})
        table.add_row(f"{filing.accession_no}:{len(table.rows) + 1}", row,
                      src=[table.add_source(provenance.source_of(filing))])
    _docs.note_more(main, more, limit)
    if main.rows:
        main.warn("Shares and prices are as filed, not adjusted for later share splits.")
    return datasets(**tables)


# --- planned sales ---------------------------------------------------------


def parse_144(xml: str) -> dict[str, Any]:
    from edgar.ownership.form144 import Form144

    data = Form144.parse_xml(xml)
    notice = data["notice_signature"]
    return values.jsonable({
        "seller": names.person_name(data["person_selling"], order="first_last"),
        "relationships": ", ".join(data["relationships"] or []),
        "issuer_cik": names.cik10(data["issuer_cik"]),
        "plan_dates": [d for d in (values.parse_date(x) for x in
                                   getattr(notice, "plan_adoption_dates", None) or []) if d],
        "notice_date": values.parse_date(getattr(notice, "notice_date", None)),
        "remarks": values.clean_text(data["remarks"]),
        "planned": data["securities_information"].to_dict("records"),
        "acquired": data["securities_to_be_sold"].to_dict("records"),
        "sold": data["securities_sold_past_3_months"].to_dict("records"),
    })


def _joined(items: Iterable[Any]) -> str | None:
    return "; ".join(dict.fromkeys(t for t in map(values.clean_text, items) if t)) or None


@method(
    "planned_sales",
    title="Planned insider sales (Form 144)",
    params=[_COMPANY, Param("start_date", "date"), Param("end_date", "date"), _limit(40, 200)],
    forms=["144"],
    cache=cache.LIST,
)
def planned_sales(ctx: Context, company: str, start_date: str | None, end_date: str | None,
                  limit: int) -> dict[str, object]:
    owner, listed, more = _docs.company_filings(
        ctx, company, ["144"], limit=limit, start=start_date, end=end_date)
    planned = Dataset(
        "planned_sales", f"{owner['name']}: planned sales",
        [
            Column("filed", "Filed", "date"), Column("seller", "Seller"),
            Column("relationship", "Relationship"), Column("security", "Security"),
            Column("shares", "Shares to sell", "shares"),
            Column("market_value", "Market value", "money", unit="USD"),
            Column("outstanding", "Shares outstanding", "shares"),
            Column("percent", "Of outstanding", "percent"),
            Column("sale_date", "Approximate sale date", "date"),
            Column("broker", "Broker"), Column("exchange", "Exchange"),
            Column("acquired_as", "How acquired"),
            Column("plan_adopted", "10b5-1 plan adopted", "date"),
            Column("remarks", "Remarks"), Column("accession", "Accession"),
        ],
        entity=owner, currency="USD",
    )
    past = Dataset(
        "sales_past_3_months", f"{owner['name']}: sold in the three months before a notice",
        [
            Column("sale_date", "Sold", "date"), Column("seller", "Seller"),
            Column("security", "Security"), Column("shares", "Shares", "shares"),
            Column("proceeds", "Gross proceeds", "money", unit="USD"),
            Column("accession", "Latest notice"),
        ],
        entity=owner, currency="USD",
    )
    records = []
    for filing, doc in _docs.read_each(
            ctx, listed, "144", lambda f: parse_144(_docs.xml_of(f)), planned):
        if doc["issuer_cik"] and doc["issuer_cik"] != owner["cik"]:
            planned.cleaned("other_issuer", 1, "notices about another company left out")
            continue
        records.append((filing, doc))
    records, replaced = amendments.apply_amendments(
        records,
        key=lambda r: (r[1]["seller"], tuple(sorted(str(p.get("approx_sale_date"))
                                                    for p in r[1]["planned"]))),
        accession=lambda r: r[0].accession_no, form=lambda r: r[0].form,
        filed=lambda r: values.to_date(r[0].filing_date))
    planned.cleaned("amendments", replaced, "notices replaced by a later amendment")

    seen: set[tuple[Any, ...]] = set()
    for filing, doc in records:
        src = planned.add_source(provenance.source_of(filing))
        for item in doc["planned"]:
            units = values.parse_number(item.get("units_to_be_sold"))
            outstanding = values.parse_number(item.get("units_outstanding"))
            planned.add_row(
                f"{filing.accession_no}:{len(planned.rows) + 1}",
                {
                    "filed": filing.filing_date, "seller": doc["seller"],
                    "relationship": doc["relationships"],
                    "security": item.get("security_class"), "shares": units,
                    "market_value": item.get("market_value"), "outstanding": outstanding,
                    "percent": units / outstanding if units is not None and outstanding else None,
                    "sale_date": item.get("approx_sale_date"), "broker": item.get("broker_name"),
                    "exchange": item.get("exchange_name"),
                    "acquired_as": _joined(a.get("nature_of_acquisition") for a in doc["acquired"]),
                    "plan_adopted": min(doc["plan_dates"], default=None),
                    "remarks": doc["remarks"], "accession": filing.accession_no,
                },
                src=[src],
            )
        for item in doc["sold"]:
            seller = names.person_name(item.get("seller_name"), order="first_last")
            day = values.parse_date(item.get("sale_date"))
            key = (seller, day, item.get("security_class"),
                   item.get("amount_sold"), item.get("gross_proceeds"))
            if key in seen:
                past.cleaned("dedupe", 1, "the same sale repeated in another notice")
                continue
            seen.add(key)
            past.add_row(
                f"{filing.accession_no}:{len(past.rows) + 1}",
                {"sale_date": day, "seller": seller, "security": item.get("security_class"),
                 "shares": item.get("amount_sold"), "proceeds": item.get("gross_proceeds"),
                 "accession": filing.accession_no},
                src=[past.add_source(provenance.source_of(filing))],
            )
    _docs.note_more(planned, more, limit)
    return datasets(planned=planned, past_sales=past)


# --- 13F -------------------------------------------------------------------


def parse_13f(filing: Any) -> dict[str, Any]:
    """One 13F filing: its cover page and its holdings, values as filed."""
    from edgar.thirteenf.parsers.infotable_xml import parse_infotable_xml
    from edgar.thirteenf.parsers.primary_xml import parse_primary_document_xml

    primary = information = None
    for item in filing.attachments:
        name = str(item.document).lower()
        kind = str(item.document_type).upper()
        if not name.endswith(".xml"):
            continue
        content = item.content
        if isinstance(content, bytes):
            content = content.decode("utf-8", "replace")
        if kind == "INFORMATION TABLE" or "informationTable" in content[:2000]:
            information = content
        elif kind.startswith("13F"):
            primary = content
    if primary is None:
        raise ValueError("no 13F cover page")
    cover = parse_primary_document_xml(primary)
    holdings = []
    if information:
        frame = parse_infotable_xml(information)
        holdings = frame.to_dict("records")
    info = cover.cover_page.amendment_info
    summary = cover.summary_page
    return values.jsonable({
        "manager": names.firm_name(cover.cover_page.filing_manager.name),
        "period": cover.report_period.date(),
        "amendment": getattr(info, "amendment_type", None) if cover.cover_page.is_amendment else None,
        "total": summary.total_value or None,
        "entries": summary.total_holdings or None,
        "holdings": holdings,
    })


def _quarter(parts: list[tuple[Any, dict[str, Any]]], table: Dataset) -> dict[str, Any]:
    """One report period from its filings: restatements replace, additions add."""
    parts = sorted(parts, key=lambda p: (str(p[0].filing_date), p[0].accession_no))
    base = 0
    for index, (filing, doc) in enumerate(parts):
        restates = amendments.is_amendment(filing.form) and "NEW" not in str(doc["amendment"]).upper()
        if not amendments.is_amendment(filing.form) or restates:
            base = index
    table.cleaned("amendments", base, "13F filings replaced by a restatement")
    used = parts[base:]
    positions: dict[tuple[Any, ...], dict[str, Any]] = {}
    total_filed: float | None = 0
    checks = []
    for filing, doc in used:
        filed = values.to_date(filing.filing_date)
        raw = doc["holdings"]
        factor = scale.thirteenf_factor(
            [h["Value"] for h in raw],
            [h["SharesPrnAmount"] if h["Type"] == "Shares" else None for h in raw], filed)
        if factor != 1:
            table.cleaned("thousands", len(raw), "13F values filed in thousands, now dollars")
        if raw and doc["total"] is not None:
            found = sum(h["Value"] for h in raw)
            difference = (doc["total"] - found) * factor
            checks.append((filing.accession_no, difference,
                           abs(doc["total"] - found) <= max(1, len(raw) / 2)))
        for h in raw:
            cusip, valid = names.cusip(h["Cusip"])
            put_call = values.clean_text(h["PutCall"])
            key = (cusip, put_call.title() if put_call else None, h["Type"])
            position = positions.get(key)
            if position is None:
                position = positions[key] = {
                    "issuer": names.firm_name(h["Issuer"]),
                    "class": values.clean_text(h["Class"]), "cusip": cusip, "valid": valid,
                    "ticker": names.ticker(h.get("Ticker")), "put_call": key[1],
                    "type": h["Type"], "value": 0, "shares": 0, "sole": 0, "shared": 0,
                    "none": 0, "filing": filing,
                }
            else:
                table.cleaned("aggregate", 1, "lines of one security added together")
            position["value"] += h["Value"] * factor
            position["shares"] += h["SharesPrnAmount"]
            for short, field in (("sole", "SoleVoting"), ("shared", "SharedVoting"),
                                 ("none", "NonVoting")):
                position[short] += h.get(field) or 0
    return {"positions": positions, "checks": checks, "filings": [f for f, _ in used]}


@method(
    "institution",
    title="13F holdings and changes",
    params=[
        Param("company", "company", required=True, description="the manager: name, CIK or ticker"),
        Param("period", "date", description="quarter end; the latest when absent"),
    ],
    forms=["13F-HR"],
    cache=cache.LIST,
)
def institution(ctx: Context, company: str, period: str | None) -> dict[str, object]:
    owner, listed, _ = _docs.company_filings(ctx, company, ["13F-HR"], limit=60)
    if not listed:
        raise no_data(f"{owner['name']} has filed no 13F holdings report")
    by_period: dict[str, list[Any]] = {}
    for filing in listed:
        day = values.parse_date(getattr(filing, "report_date", None))
        if day:
            by_period.setdefault(day, []).append(filing)
    periods = sorted(by_period, reverse=True)
    if period:
        periods = [p for p in periods if p <= period]
        if not periods or periods[0] != period:
            raise no_data(f"no 13F for the quarter ended {period}")
    if not periods:
        raise no_data("the 13F filings name no report period")

    table = Dataset(
        "holdings", f"{owner['name']}: 13F holdings at {periods[0]}",
        [
            Column("issuer", "Issuer"), Column("class", "Class"), Column("cusip", "CUSIP"),
            Column("ticker", "Ticker"), Column("put_call", "Put or call"),
            Column("amount_type", "Amount is"),
            Column("value", "Value", "money", unit="USD"),
            Column("weight", "Weight", "percent", description="of all reported value"),
            Column("shares", "Shares or principal", "shares"),
            Column("prior_shares", "Quarter before", "shares"),
            Column("share_change", "Change", "shares"),
            Column("share_change_percent", "Change %", "percent"),
            Column("prior_value", "Value before", "money", unit="USD"),
            Column("status", "Status"),
            Column("voting_sole", "Sole voting", "shares"),
            Column("voting_shared", "Shared voting", "shares"),
            Column("voting_none", "No voting", "shares"),
        ],
        entity=owner, currency="USD",
    )

    def quarter(day: str) -> dict[str, Any] | None:
        parts = list(_docs.read_each(ctx, by_period[day], "13f", parse_13f, table))
        # A missing part would show false changes.
        return _quarter(parts, table) if len(parts) == len(by_period[day]) else None

    current = quarter(periods[0])
    if current is None:
        raise no_data(f"the 13F for {periods[0]} could not be read completely")
    prior = None
    if len(periods) > 1:
        gap = (values.to_date(periods[0]) - values.to_date(periods[1])).days
        if 80 <= gap <= 100:
            prior = quarter(periods[1])
    if prior is None:
        table.warn("The quarter before is not available, so there are no changes.")
    for number, difference, ok in current["checks"]:
        table.check({"name": "holdings total = cover page total", "row": number,
                     "ok": ok, "difference": difference})

    now = current["positions"]
    before = prior["positions"] if prior else {}
    total = sum(p["value"] for p in now.values())
    ordered = sorted(now.items(), key=lambda item: -item[1]["value"])
    ordered += [(k, p) for k, p in before.items() if k not in now]
    for key, p in ordered:
        held = key in now
        old = before.get(key)
        shares = p["shares"] if held else 0
        old_shares = old["shares"] if old else (0 if prior else None)
        flags: dict[str, list[str]] = {}
        status = change = percent = None
        if prior:
            change = shares - old_shares
            percent = change / old_shares if old_shares else None
            status = ("closed" if not held else "new" if not old else
                      "added" if change > 0 else "reduced" if change < 0 else "unchanged")
            if held and old and _looks_split(p, old):
                flags = {"share_change": ["suspect"], "shares": ["suspect"]}
                table.warn("A share change marked suspect may be a stock split, not a trade.")
        if not p["valid"]:
            flags["cusip"] = ["suspect"]
        source = (current if held else prior)["filings"]
        table.add_row(
            ":".join(str(k) for k in key if k),
            {
                "issuer": p["issuer"], "class": p["class"], "cusip": p["cusip"],
                "ticker": p["ticker"], "put_call": p["put_call"], "amount_type": p["type"],
                "value": p["value"] if held else 0,
                "weight": (p["value"] / total if held else 0) if total else None,
                "shares": shares, "prior_shares": old_shares, "share_change": change,
                "share_change_percent": percent,
                "prior_value": old["value"] if old else (0 if prior else None),
                "status": status,
                "voting_sole": p["sole"] if held else 0,
                "voting_shared": p["shared"] if held else 0,
                "voting_none": p["none"] if held else 0,
            },
            src=[table.add_source(provenance.source_of(f)) for f in source],
            flags=flags,
        )

    summary = Dataset(
        "summary", f"{owner['name']}: 13F summary",
        [
            Column("period", "Quarter end", "date"), Column("positions", "Positions", "int"),
            Column("value", "Total value", "money", unit="USD"),
            Column("prior_period", "Compared with", "date"),
            Column("prior_value", "Value then", "money", unit="USD"),
        ],
        entity=owner, currency="USD",
    )
    summary.add_row(periods[0], {
        "period": periods[0], "positions": len(now), "value": total,
        "prior_period": periods[1] if prior else None,
        "prior_value": sum(p["value"] for p in before.values()) if prior else None,
    }, src=[summary.add_source(provenance.source_of(f)) for f in current["filings"]])
    return datasets(holdings=table, summary=summary)


def _looks_split(now: dict[str, Any], old: dict[str, Any]) -> bool:
    """Shares and price moved by the same whole factor in opposite directions."""
    if now["put_call"] or not (now["shares"] and old["shares"] and now["value"] and old["value"]):
        return False
    shares = now["shares"] / old["shares"]
    price = (old["value"] / old["shares"]) / (now["value"] / now["shares"])
    for factor in (shares, 1 / shares):
        other = price if factor == shares else 1 / price
        if factor >= 1.45 and abs(factor - round(factor * 2) / 2) < 0.01 and 0.7 < other / factor < 1.3:
            return True
    return False


# --- 13D and 13G -----------------------------------------------------------

_LARGE_FORMS = ["SC 13D", "SC 13G", "SCHEDULE 13D", "SCHEDULE 13G"]


def parse_13(form: str, xml: str) -> dict[str, Any]:
    from edgar.beneficial_ownership.schedule13 import Schedule13D, Schedule13G

    active = "13D" in form.upper()
    data = (Schedule13D if active else Schedule13G).parse_xml(xml)
    issuer = data.get("issuer_info")
    items = data.get("items")
    people = []
    for person in data["reporting_persons"]:
        unreported = person.unreported_fields
        figure = lambda name: None if name in unreported else getattr(person, name)  # noqa: E731
        percent = figure("percent_of_class")
        people.append({
            "cik": names.cik10(person.cik),
            "name": names.person_name(person.name),
            "type": values.clean_text(person.type_of_reporting_person),
            "shares": figure("aggregate_amount"),
            "percent": None if percent is None else round(percent / 100, 8),
            "sole_voting": figure("sole_voting_power"),
            "shared_voting": figure("shared_voting_power"),
            "sole_dispositive": figure("sole_dispositive_power"),
            "shared_dispositive": figure("shared_dispositive_power"),
            "group": values.clean_text(person.member_of_group),
        })
    return values.jsonable({
        "issuer": names.firm_name(issuer.name) if issuer else None,
        "issuer_cik": names.cik10(issuer.cik) if issuer else None,
        "cusip": issuer.cusip if issuer else None,
        "class": data["security_info"].title if data.get("security_info") else None,
        "event": values.parse_date(data.get("date_of_event") or data.get("event_date")),
        "purpose": values.clean_text(getattr(items, "item4_purpose_of_transaction", None))
        if active else None,
        "people": people,
    })


@method(
    "large_holders",
    title="Large holders (13D, 13G)",
    params=[_COMPANY, _limit(40, 200)],
    forms=_LARGE_FORMS,
    cache=cache.LIST,
)
def large_holders(ctx: Context, company: str, limit: int) -> dict[str, object]:
    owner, listed, more = _docs.company_filings(ctx, company, _LARGE_FORMS, limit=limit)
    columns = [
        Column("filed", "Filed", "date"), Column("event", "Event date", "date"),
        Column("form", "Form"), Column("intent", "Kind"), Column("holder", "Holder"),
        Column("holder_type", "Holder type"), Column("issuer", "Issuer"),
        Column("cusip", "CUSIP"), Column("class", "Class"),
        Column("shares", "Shares", "shares",
               description="joint filers report the same shares: do not add rows"),
        Column("percent", "Of class", "percent"),
        Column("sole_voting", "Sole voting", "shares"),
        Column("shared_voting", "Shared voting", "shares"),
        Column("sole_dispositive", "Sole dispositive", "shares"),
        Column("shared_dispositive", "Shared dispositive", "shares"),
        Column("purpose", "Purpose"), Column("accession", "Accession"),
    ]
    current = Dataset("large_holders", f"{owner['name']}: latest 13D and 13G by holder",
                      columns, entity=owner)
    stakes = Dataset("stakes", f"Stakes {owner['name']} holds in others",
                     columns, entity=owner)
    history = Dataset("large_holder_filings", f"{owner['name']}: 13D and 13G history",
                      columns, entity=owner)

    def build(filing: Any) -> dict[str, Any] | None:
        text = filing.xml()
        return parse_13(filing.form, text) if text else None

    latest: set[tuple[Any, ...]] = set()
    ordered = sorted(listed, key=lambda f: (str(f.filing_date), f.accession_no), reverse=True)
    for filing, doc in _docs.read_each(ctx, ordered, "13dg", build, history):
        kind = "Active (13D)" if "13D" in filing.form.upper() else "Passive (13G)"
        base = {"filed": filing.filing_date, "form": filing.form, "intent": kind,
                "accession": filing.accession_no}
        if doc is None:
            history.warn("Filings from before December 2024 are free text: listed without figures.")
            history.add_row(filing.accession_no, base,
                            src=[history.add_source(provenance.source_of(filing))])
            continue
        cusip, valid = names.cusip(doc["cusip"])
        for person in doc["people"]:
            row = {
                **base, "event": doc["event"], "holder": person["name"],
                "holder_type": person["type"], "issuer": doc["issuer"], "cusip": cusip,
                "class": doc["class"], "purpose": doc["purpose"],
                **{k: person[k] for k in ("shares", "percent", "sole_voting", "shared_voting",
                                          "sole_dispositive", "shared_dispositive")},
            }
            flags = {"cusip": ["suspect"]} if cusip and not valid else None
            key = (doc["issuer_cik"], cusip, names.name_key(person["name"]))
            targets = [history]
            # SEC files a company's reports on others under it as well.
            own = doc["issuer_cik"] and doc["issuer_cik"] != owner["cik"]
            now = stakes if own else current
            if key not in latest:
                latest.add(key)
                if person["shares"] == 0:
                    now.cleaned("exited", 1, "holders whose last statement is of no shares")
                else:
                    targets.append(now)
            else:
                now.cleaned("amendments", 1, "earlier statements superseded")
            for table in targets:
                table.add_row(f"{filing.accession_no}:{len(table.rows) + 1}", row,
                              src=[table.add_source(provenance.source_of(filing))], flags=flags)
    for table in (current, history):
        _docs.note_more(table, more, limit)
    if any(w.startswith("Filings from before") for w in history.warnings):
        current.warn("Older text-only filings are not in this table; see the history.")
    if stakes.rows:
        return datasets(current=current, stakes=stakes, history=history)
    return datasets(current=current, history=history)
