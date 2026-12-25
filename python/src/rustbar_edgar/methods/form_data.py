"""The general path: any other form edgartools can parse, as datasets."""

from __future__ import annotations

from typing import Any

from rustbar_edgar import cache
from rustbar_edgar import filings as provenance
from rustbar_edgar.clean import names
from rustbar_edgar.context import Context
from rustbar_edgar.dataset import datasets
from rustbar_edgar.errors import no_data
from rustbar_edgar.methods import _objects as objects
from rustbar_edgar.registry import Param, method


@method("form_data", title="Any form's data", params=[
    Param("accession", "accession", required=True, description="0000320193-26-000123"),
], cache=cache.FOREVER)
def form_data(ctx: Context, accession: str) -> Any:
    filing = provenance.get_filing(accession)
    ctx.progress(1, 2, f"reading {filing.form}")
    found = filing.obj()
    if found is None:
        raise no_data(f"Form {filing.form} has no structured data; use filing_document to read it")
    title = f"{names.firm_name(filing.company)}: {filing.form}"
    about = {"entity": objects.owner(filing), "source": provenance.source_of(filing)}
    try:
        tables = objects.everything(found, title, **about)
    except Exception as exc:
        if getattr(exc, "kind", None) != "no_data":
            raise
        frame = found.to_dataframe() if hasattr(found, "to_dataframe") else None
        if frame is None or not len(frame):
            raise no_data(f"Form {filing.form} is prose or financial statements; "
                          "use filing_document or financials") from None
        tables = {"records": objects.table("records", title, objects.plain(frame), **about)}
    return datasets(**tables)
