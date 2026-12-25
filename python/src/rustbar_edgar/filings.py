"""Provenance: the filing behind a row, and fetching one by accession number."""

from __future__ import annotations

from typing import Any

from rustbar_edgar import dataset
from rustbar_edgar.clean import names, values
from rustbar_edgar.errors import not_found

ARCHIVE = "https://www.sec.gov/Archives/edgar/data"


def filing_url(cik: Any, accession: Any) -> str | None:
    """The filing's index page."""
    number, owner = names.accession(accession), names.cik10(cik)
    if not number or not owner:
        return None
    return f"{ARCHIVE}/{int(owner)}/{number.replace('-', '')}/{number}-index.html"


def source_of(filing: Any) -> dict[str, str | None]:
    """A ``Dataset`` source for an edgartools ``Filing``.

    Only fields already loaded are read: asking a plain filing for its period
    would download it.
    """
    period = getattr(filing, "__dict__", {}).get("report_date")
    return dataset.source(
        filing.accession_no,
        filing.form,
        filing.filing_date,
        period,
        filing_url(filing.cik, filing.accession_no),
    )


def get_filing(accession: str) -> Any:
    """The edgartools ``Filing`` for an accession number, or ``not_found``."""
    from edgar import get_by_accession_number

    number = names.accession(accession)
    if number is None:
        raise not_found(f"{values.clean_text(accession)!r} is not an accession number")
    filing = get_by_accession_number(number)
    if filing is None:
        raise not_found(f"SEC has no filing {number}")
    return filing
