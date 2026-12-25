"""From what a user typed (ticker, CIK or name) to a company."""

from __future__ import annotations

from collections.abc import Iterable, Sequence
from dataclasses import dataclass
from functools import lru_cache
from typing import Any

from rustbar_edgar import dataset, guard
from rustbar_edgar.clean import names, values
from rustbar_edgar.errors import ServiceError, not_found

#: A name must match this well to be taken without asking.
_CERTAIN = 80


@dataclass(frozen=True)
class Listing:
    cik: int
    name: str
    tickers: tuple[str, ...] = ()
    exchanges: tuple[str, ...] = ()


@dataclass(frozen=True)
class Match:
    listing: Listing
    #: 0 to 100.
    score: int


@lru_cache(maxsize=1)
def listed_companies() -> tuple[Listing, ...]:
    """Every company with a ticker, biggest first (SEC's own order)."""
    from edgar.reference.tickers import get_company_tickers

    frame = get_company_tickers()
    exchanges = frame["exchange"] if "exchange" in frame else [None] * len(frame)
    found: dict[int, tuple[str, list[str], list[str]]] = {}
    for cik, symbol, name, market in zip(
        frame["cik"], frame["ticker"], frame["company"], exchanges
    ):
        entry = found.setdefault(int(cik), (str(name), [], []))
        for value, into in ((names.ticker(symbol), entry[1]), (values.clean_text(market), entry[2])):
            if value and value not in into:
                into.append(value)
    return tuple(
        Listing(cik, names.firm_name(name) or name, tuple(symbols), tuple(markets))
        for cik, (name, symbols, markets) in found.items()
    )


def rank(query: str, listings: Iterable[Listing], limit: int = 20) -> list[Match]:
    """Best matches first; equally good ones keep the given order."""
    from rapidfuzz import fuzz

    symbol = names.ticker(query)
    wanted = names.name_key(query)
    words = wanted.split()
    matches: list[Match] = []
    for listing in listings:
        key = names.name_key(listing.name)
        if symbol and symbol in listing.tickers:
            score = 100
        elif not wanted or not key:
            continue
        elif key == wanted:
            score = 99
        elif key.startswith(wanted + " "):
            score = 90
        elif len(wanted) >= 3 and key.startswith(wanted):
            score = 85
        elif all(any(part.startswith(word) for part in key.split()) for word in words):
            score = 80
        else:
            ratio = fuzz.ratio(wanted, key)
            if ratio < 70:
                continue
            score = int(ratio * 0.75)
        matches.append(Match(listing, score))
    matches.sort(key=lambda m: -m.score)
    return matches[:limit]


def search_all_filers(query: str, limit: int = 20) -> list[Match]:
    """Search every filer's name, listed or not (funds, managers, people).

    The first call downloads SEC's full name list, tens of megabytes.
    """
    from edgar.entity.tickers import get_cik_lookup_data

    wanted = names.name_key(query).split()
    if not wanted:
        return []
    frame = get_cik_lookup_data()
    candidates = frame[frame["name"].str.casefold().str.contains(wanted[0], regex=False)]
    listings = (
        Listing(int(cik), names.firm_name(name) or name)
        for name, cik in zip(candidates["name"], candidates["cik"])
    )
    unique: dict[int, Match] = {}
    for match in rank(query, listings, limit=10_000):
        unique.setdefault(match.listing.cik, match)
    return list(unique.values())[:limit]


def _as_cik(text: str) -> int | None:
    number = names.cik10(text)
    return int(number) if number else None


def _bundled_cik(symbol: str) -> int | None:
    """The ticker tables that ship with edgartools, no request made."""
    from edgar.reference.tickers import find_retired_ticker_cik

    for listing in listed_companies():
        if symbol in listing.tickers:
            return listing.cik
    return find_retired_ticker_cik(symbol)


def _ticker_cik(text: str) -> int | None:
    symbol = names.ticker(text)
    if symbol is None or len(symbol) > 8:
        return None
    if not guard.documents_allowed():
        return _bundled_cik(symbol)
    from edgar.reference.tickers import find_cik

    return find_cik(symbol)


def _suggestions(matches: Sequence[Match]) -> str:
    named = [
        f"{m.listing.name} ({m.listing.tickers[0] if m.listing.tickers else m.listing.cik})"
        for m in matches[:3]
    ]
    return f" Did you mean: {', '.join(named)}?" if named else ""


def resolve_cik(text: str) -> int:
    """The CIK for a ticker, CIK or company name; ``not_found`` otherwise."""
    cleaned = values.clean_text(text)
    if cleaned is None:
        raise not_found("no company was named")
    number = _as_cik(cleaned)
    if number is None:
        number = _ticker_cik(cleaned)
    if number is not None:
        return number
    matches = rank(cleaned, listed_companies(), limit=3)
    if matches and matches[0].score >= _CERTAIN:
        return matches[0].listing.cik
    # Unlisted filers (managers, funds, private issuers) by their exact name.
    try:
        everyone = search_all_filers(cleaned, limit=3)
    except ServiceError as exc:
        hint = f"No listed company matches {cleaned!r}.{_suggestions(matches)}"
        raise ServiceError("not_found", f"{hint} {exc.message}") from None
    if everyone and everyone[0].score >= 99:
        return everyone[0].listing.cik
    raise not_found(f"No company matches {cleaned!r}.{_suggestions(matches or everyone)}")


def resolve(text: str) -> Any:
    """The edgartools ``Company`` for a ticker, CIK or name."""
    from edgar import Company
    from edgar.exceptions import CompanyNotFoundError

    cik = resolve_cik(text)
    try:
        company = Company(cik)
        if company.not_found:
            raise not_found(f"SEC has no filer with CIK {cik}")
    except CompanyNotFoundError as exc:
        raise ServiceError("not_found", f"SEC has no filer with CIK {cik}") from exc
    return company


def entity_of(company: Any) -> dict[str, object]:
    """``Dataset.entity`` for an edgartools ``Company``."""
    data = company.data
    return dataset.entity(company.cik, company.name, data.tickers or (), data.exchanges or ())
