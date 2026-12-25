"""What the document-reading methods share: choosing filings and reading them once."""

from __future__ import annotations

import logging
from collections.abc import Callable, Iterator, Sequence
from typing import Any

from rustbar_edgar import company as companies
from rustbar_edgar.context import Context
from rustbar_edgar.dataset import Dataset
from rustbar_edgar.errors import classify

log = logging.getLogger("rustbar_edgar")
_REFUSED = ("identity", "rate_limited", "network")


def company_filings(
    ctx: Context,
    company: str,
    forms: Sequence[str],
    *,
    limit: int,
    start: str | None = None,
    end: str | None = None,
) -> tuple[dict[str, object], list[Any], bool]:
    """``(entity, filings newest first, more exist)`` from data.sec.gov."""
    found = companies.resolve(company)
    owner = companies.entity_of(found)
    ctx.check()
    wanted = {f.upper() for f in forms} | {f"{f.upper()}/A" for f in forms}
    period = f"{start or ''}:{end or ''}" if start or end else None
    picked: list[Any] = []
    more = False
    # The recent page is enough when it already holds more than asked for.
    for full in (False, True):
        listed = found.get_filings(form=list(forms), amendments=True, trigger_full_load=full)
        picked, more = [], False
        if listed is None:
            continue
        if period:
            listed = listed.filter(filing_date=period)
        for index in range(len(listed) if listed is not None else 0):
            filing = listed.get_filing_at(index)
            if filing.form.upper() not in wanted:
                continue
            if len(picked) == limit:
                more = True
                break
            picked.append(filing)
        if more:
            break
    return owner, picked, more


def read_each(
    ctx: Context,
    filings: Sequence[Any],
    kind: str,
    build: Callable[[Any], Any],
    table: Dataset,
) -> Iterator[tuple[Any, Any]]:
    """``(filing, build(filing))``, each filing read once and then cached.

    A filing that cannot be read is named in a warning. A refusal by SEC stops
    the reading: an error when nothing was read, a warning otherwise.
    """
    done = 0
    for index, filing in enumerate(filings):
        ctx.progress(index, len(filings), f"{filing.form} {filing.filing_date}")
        try:
            result = ctx.cached([kind, filing.accession_no], lambda: build(filing))
        except Exception as exc:
            error = classify(exc)
            if error.kind in _REFUSED:
                if not done:
                    raise error from exc
                table.warn(f"Incomplete: {error.message}")
                ctx.no_store()
                return
            log.warning("Could not read %s: %s", filing.accession_no, exc)
            table.warn(f"Could not read {filing.form} {filing.accession_no}; it is left out.")
            table.cleaned("unreadable", 1, "filings left out")
            ctx.no_store()
            continue
        done += 1
        yield filing, result


def xml_of(filing: Any) -> str:
    text = filing.xml()
    if not text:
        raise ValueError("the filing has no XML document")
    return text


def note_more(table: Dataset, more: bool, limit: int) -> None:
    if more:
        table.warn(f"Only the newest {limit} filings were read; raise 'limit' or narrow the dates.")
