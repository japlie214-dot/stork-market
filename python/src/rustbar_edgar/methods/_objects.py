"""Any edgartools object or frame as datasets, by the cleaning rules.

Not a method module; the fund, filer and ``form_data`` methods share it.
"""

from __future__ import annotations

import dataclasses
import re
from collections.abc import Iterable, Mapping
from datetime import date, datetime
from decimal import Decimal
from enum import Enum
from typing import Any

from rustbar_edgar import company as companies
from rustbar_edgar import filings as provenance
from rustbar_edgar.clean import amendments, names, values
from rustbar_edgar.dataset import Column, Dataset, cursor_offset
from rustbar_edgar.errors import bad_request, no_data, not_found

#: Never sent on: the filer's EDGAR access code and other secrets.
_SECRET = re.compile(r"(^|_)(ccc|password|passphrase)($|_)")
#: Back references and caches, not data.
_SKIP = {"filing", "fund_company", "header_obj", "logger"}
_FUND_ID = re.compile(r"^(S\d{9}|C\d{9}|[A-Z]{4}X)$")
_TICKER = re.compile(r"^[A-Z]{1,5}$")
_ISO = re.compile(r"^\d{4}-\d{2}-\d{2}$|^\d{2}[-/]\d{2}[-/]\d{4}$")


# --- finding the filing ----------------------------------------------------


def is_fund(wanted: str) -> bool:
    """Whether this names one fund: a series, a class, or the ticker of either.

    An ETF's ticker looks like any other, so SEC's list of funds is asked. Taken
    for a company, SCHG would be all of Schwab's trust, and its newest report
    that of whichever sister fund filed last.
    """
    if _FUND_ID.match(wanted):
        return True
    from edgar.funds.core import is_fund_class_ticker

    return bool(_TICKER.match(wanted)) and is_fund_class_ticker(wanted)


def find_filing(company: str | None, accession: str | None, forms: list[str]) -> Any:
    """The filing named, or the newest of ``forms`` by the company or fund."""
    if accession:
        filing = provenance.get_filing(accession)
        if forms and amendments.base_form(filing.form).upper() not in {f.upper() for f in forms}:
            raise bad_request(f"{accession} is a {filing.form}, not one of {', '.join(forms)}")
        return filing
    if not company:
        raise bad_request("name a company or an accession number")
    wanted = company.strip().upper()
    if is_fund(wanted):
        from edgar.funds import find_fund

        found = find_fund(wanted)
        if found is None:
            raise not_found(f"SEC has no fund {wanted}")
        series = getattr(found, "series", None) or found
        listed = series.get_filings(form=forms or None)
    else:
        listed = companies.resolve(company).get_filings(form=forms or None)
    filing = next(iter(listed), None) if listed is not None else None
    if filing is None:
        raise no_data(f"{company} has no {' or '.join(forms) or 'filing'} on file")
    return filing


def parsed(filing: Any, parse: Any) -> Any:
    """``parse(filing)``, or ``no_data`` when the filing holds nothing to read."""
    found = parse(filing)
    if found is None:
        raise no_data(f"{filing.form} {filing.accession_no} has no structured data to read")
    return found


# --- objects to plain data -------------------------------------------------


def snake(name: str) -> str:
    text = re.sub(r"([a-z0-9])([A-Z])", r"\1_\2", str(name).lstrip("_"))
    return re.sub(r"[^0-9a-z]+", "_", text.lower()).strip("_") or "value"


def plain(obj: Any, depth: int = 0) -> Any:
    """Dicts, lists and scalars only. Frames become lists of dicts."""
    if obj is None or isinstance(obj, (bool, str, int, float, Decimal, date, datetime)):
        return obj
    if isinstance(obj, Enum):
        return plain(obj.value, depth)
    if isinstance(obj, bytes) or callable(obj) or depth > 8:
        return None
    kind = type(obj).__name__
    if kind == "DataFrame":
        frame = obj if obj.index.name is None else obj.reset_index()
        return [plain(record, depth + 1) for record in frame.to_dict("records")]
    if kind == "Series":
        return plain(obj.to_dict(), depth)
    if isinstance(obj, Mapping):
        items = obj.items()
    elif isinstance(obj, (list, tuple, set)):
        return [plain(item, depth + 1) for item in obj]
    elif hasattr(type(obj), "model_fields"):
        items = ((f, getattr(obj, f)) for f in type(obj).model_fields)
    elif dataclasses.is_dataclass(obj):
        items = ((f.name, getattr(obj, f.name)) for f in dataclasses.fields(obj))
    elif hasattr(obj, "item") and not hasattr(obj, "__len__"):  # numpy scalar
        return obj.item()
    elif hasattr(obj, "__dict__") and type(obj).__module__.startswith(("edgar", "tests", "test_")):
        items = (
            (k, v) for k, v in vars(obj).items() if not (k.startswith("_") and v is None)
        )
    else:
        # pandas NA, NaT and anything else with no data in it
        text = str(obj)
        # A repr of a parser or a page element is not data.
        return None if text in ("<NA>", "NaT", "nan") or " object at 0x" in text else text
    out = {}
    for key, value in items:
        name = snake(key)
        if name in _SKIP or _SECRET.search(name):
            continue
        out[name] = plain(value, depth + 1)
    return out


# --- plain data to datasets ------------------------------------------------


def label(key: str) -> str:
    text = key.replace("_", " ").strip().capitalize()
    for short in ("cik", "cusip", "isin", "lei", "crd", "nav", "sec", "etf", "usd", "mpid", "id"):
        text = re.sub(rf"\b{short}\b", short.upper(), text, flags=re.IGNORECASE)
    return text or key


_MONEY = {"value", "amount", "asset", "assets", "liabilities", "cost", "fee", "fees", "commission",
          "commissions", "balance", "usd", "cash", "proceeds", "revenue", "income", "debt",
          "received", "sales", "sold", "remaining", "investment", "price", "cogs", "paid"}
_NOT_MONEY = {"number", "count", "num", "cik", "crd", "id", "no", "code", "date", "type"}
_PLAIN_NUMBER = re.compile(r"^-?(0|[1-9]\d*)(\.\d+)?$")


def _is_money(key: str) -> bool:
    words = set(key.split("_"))
    return bool(words & _MONEY) and not words & _NOT_MONEY


def guess_type(key: str, found: list[Any]) -> str:
    """A column type from the values; a name alone never scales anything."""
    if not found:
        return "text"
    if all(isinstance(v, bool) for v in found):
        return "bool"
    if key.startswith(("is_", "has_")) and all(str(v).upper() in ("Y", "N") for v in found):
        return "bool"
    if all(isinstance(v, datetime) for v in found):
        midnight = all(v.time() == datetime.min.time() for v in found)
        return "date" if midnight else "datetime"
    if all(isinstance(v, date) for v in found):
        return "date"
    if all(isinstance(v, str) for v in found):
        if "date" in key and all(_ISO.match(v.strip()) for v in found):
            return "date"
        if key.endswith("url") and all(v.startswith("http") for v in found):
            return "url"
        # XML objects keep figures as text; identifiers never match these names.
        if _is_money(key) and all(_PLAIN_NUMBER.match(v.strip()) for v in found):
            return "money"
        return "text"
    if all(isinstance(v, (int, float, Decimal)) and not isinstance(v, bool) for v in found):
        words = set(key.split("_"))
        if words & {"pct", "percent", "percentage", "rate", "ratio", "yield", "score"}:
            return "float"
        if words & {"shares"}:
            return "shares"
        if _is_money(key):
            return "money"
        return "int" if all(isinstance(v, int) for v in found) else "float"
    return "text"


def table(
    dataset: str,
    title: str,
    records: Iterable[Mapping[str, Any]],
    *,
    entity: Mapping[str, object] | None = None,
    source: Mapping[str, str | None] | None = None,
    types: Mapping[str, str] | None = None,
    percent: Iterable[str] = (),
    currency: str | None = None,
    key: str | None = None,
    columns: Iterable[str] = (),
) -> Dataset:
    """One dataset from dicts.

    ``percent`` names the columns the source writes in percent (5.2 = 5.2%);
    they are sent as fractions.
    """
    types = dict(types or {})
    scaled = set(percent)
    records = [dict(r) for r in records]
    order = list(dict.fromkeys([*columns, *(k for r in records for k in r)]))
    out = Dataset(dataset, title, entity=entity, currency=currency)
    bad_cusips = set()
    for name in order:
        found = [r[name] for r in records if not values.is_null(_scalar_text(r.get(name)))]
        kind = types.get(name) or ("percent" if name in scaled else guess_type(name, found))
        note = None
        if kind == "float" and set(name.split("_")) & {"pct", "percent", "percentage", "rate"}:
            note = "as filed; the scale is not stated"
        out.add_column(Column(name, label(name), kind, description=note))
    converted = 0
    for number, record in enumerate(records):
        flags: dict[str, list[str]] = {}
        for name in order:
            value = record.get(name)
            if name in scaled and value is not None:
                figure = values.parse_number(value)
                if figure is not None:
                    record[name] = figure / 100
                    converted += 1
            elif name == "cik" or name.endswith("_cik"):
                record[name] = names.cik10(value) or value
            elif name.endswith("cusip") and isinstance(value, str):
                text, valid = names.cusip(value)
                record[name] = text if valid else values.clean_text(value)
                if not valid and record[name]:
                    flags[name] = ["invalid_check_digit"]
                    bad_cusips.add(record[name])
            elif isinstance(value, (dict, list)):
                record[name] = _join(value)
        src = [out.add_source(source)] if source else []
        row_key = record.get(key) if key else None
        out.add_row(row_key or str(number + 1), record, src=src, flags=flags)
    out.cleaned("percent", converted, "written in percent, sent as fractions")
    out.cleaned("cusip", len(bad_cusips), "CUSIPs with a wrong check digit are flagged")
    return out


def _scalar_text(value: Any) -> Any:
    return None if isinstance(value, (dict, list)) and not value else value


def _join(value: Any) -> str | None:
    if isinstance(value, dict):
        if set(value) == {"value"}:
            return _join([value["value"]])
        parts = [f"{label(k)}: {_join(v) if isinstance(v, (dict, list)) else v}"
                 for k, v in value.items() if v not in (None, "", [], {})]
        return "; ".join(parts) or None
    parts = [_join(v) if isinstance(v, (dict, list)) else str(v) for v in value if v is not None]
    return ", ".join(p for p in parts if p) or None


def split(data: Mapping[str, Any], prefix: str = "") -> tuple[dict[str, Any], dict[str, list]]:
    """An object's single values, and each of its lists as a table of its own."""
    single: dict[str, Any] = {}
    lists: dict[str, list] = {}
    for key, value in data.items():
        name = f"{prefix}{key}"
        if isinstance(value, dict):
            more, inner = split(value, f"{name}_")
            single.update(more)
            lists.update(inner)
        elif isinstance(value, list):
            if not value:
                continue
            records = []
            for item in value:
                if isinstance(item, dict):
                    one, inner = split(item)
                    one.update({k: _join(v) for k, v in inner.items()})
                    records.append(one)
                else:
                    records.append({"value": item})
            lists[name] = records
        elif value is not None and value != "":
            single[name] = value
    return single, lists


def everything(
    obj: Any,
    title: str,
    *,
    entity: Mapping[str, object] | None = None,
    source: Mapping[str, str | None] | None = None,
) -> dict[str, Dataset]:
    """All an object holds: a ``summary`` row and one dataset per list."""
    data = plain(obj)
    if isinstance(data, list):
        data = {"records": data}
    if not isinstance(data, dict):
        raise no_data(f"{title}: nothing that can be shown as a table")
    single, lists = split(data)
    out = {}
    if single:
        out["summary"] = table("summary", title, [single], entity=entity, source=source)
    for name, records in lists.items():
        out[name] = table(name, f"{title}: {label(name).lower()}", records,
                          entity=entity, source=source)
    if not out:
        raise no_data(f"{title}: the filing holds no values")
    return out


def owner(filing: Any) -> dict[str, object]:
    return {
        "cik": names.cik10(filing.cik),
        "name": names.firm_name(filing.company),
        "tickers": [],
        "exchanges": [],
    }


def paged(records: list, cursor: str | None, limit: int) -> tuple[list, str | None]:
    start = cursor_offset(cursor)
    end = start + limit
    return records[start:end], (str(end) if end < len(records) else None)
