"""Stork's own proof-reading: what a page shows, held against the filing itself.

The statements come from SEC's companyfacts by way of edgartools. Here each
figure that names a filing is looked up again in that filing's XML with
``clean.instance``, which shares no code with the first reading.
"""

from __future__ import annotations

import logging
from typing import Any

from rustbar_edgar import cache, company as companies
from rustbar_edgar.clean import instance
from rustbar_edgar.context import Context
from rustbar_edgar.dataset import Column, Dataset
from rustbar_edgar.errors import classify, no_data
from rustbar_edgar.filings import get_filing
from rustbar_edgar.methods._facts_data import CompanyData, load
from rustbar_edgar.methods._lines import STATEMENTS
from rustbar_edgar.methods.financials import statement_rows
from rustbar_edgar.registry import Param, method

log = logging.getLogger("rustbar_edgar.verify")

#: Filings opened for one table: the newest, which hold the periods first on screen.
_FILINGS = 3
#: Flags of figures no filing states as shown: worked out from others, or for a split.
_WORKED_OUT = {"derived", "split_adjusted", "recomputed"}


def _filing(found: Any, form: str, accession: str) -> Any:
    listed = found.get_filings(form=form, trigger_full_load=False)
    for index in range(len(listed) if listed is not None else 0):
        filing = listed.get_filing_at(index)
        if filing.accession_no == accession:
            return filing
    return get_filing(accession)


def read_instance(filing: Any) -> list[list[Any]]:
    files = {a.document: a for a in filing.attachments.data_files or []}
    name = instance.instance_name(files)
    if name is None:
        raise ValueError("the filing has no figures in XML")
    body = files[name].content
    return [list(f) for f in instance.figures(body if isinstance(body, bytes) else body.encode())]


def _filed(ctx: Context, found: Any, data: CompanyData, accessions: list[str],
           table: Dataset) -> dict[str, instance.Filed]:
    out = {}
    for n, accession in enumerate(accessions):
        form = data.filings[accession][0]
        ctx.progress(n, len(accessions), f"{form} {data.filings[accession][1]}")
        try:
            rows = ctx.cached(["instance", 1, accession],
                              lambda a=accession, f=form: read_instance(_filing(found, f, a)))
        except Exception as exc:
            ctx.check()
            error = classify(exc)
            if not out and error.kind in ("identity", "rate_limited", "network"):
                raise error from exc
            log.warning("Could not read %s: %s", accession, exc)
            table.warn(f"Could not read the XML of {form} {accession}: its figures are not checked.")
            ctx.no_store()
            continue
        out[accession] = instance.Filed(instance.Figure(*r) for r in rows)
    return out


@method(
    "verify",
    title="Figures checked against the filing",
    params=[
        Param("company", required=True, description="ticker, CIK or name"),
        Param("statement", default="income", choices=("income", "balance", "cash_flow")),
        Param("period", default="annual", choices=("annual", "quarterly")),
    ],
    forms=["10-K", "10-Q", "20-F", "40-F"],
    cache=cache.LIST,
)
def verify(ctx: Context, company: str, statement: str, period: str) -> Dataset:
    data = load(ctx, company)
    kinds = {line.key: line for line in STATEMENTS[statement][2]}
    rows = statement_rows(data, statement, period)
    if not rows:
        raise no_data("There are no figures to check.")
    stated = [
        (row, key, cell) for row in rows for key, cell in row.cells.items()
        if key in kinds and cell.value is not None and len(cell.accessions) == 1
        and cell.accessions[0] in data.filings
    ]
    newest = sorted({cell.accessions[0] for _, _, cell in stated if not _WORKED_OUT & set(cell.flags)},
                    key=lambda a: (str(data.filings[a][1]), a), reverse=True)[:_FILINGS]
    table = Dataset(
        "verify", f"{data.entity['name']}: figures checked against the filing",
        [Column("period", "Period"), Column("line", "Line"), Column("shown", "Shown", "float"),
         Column("filed", "In the filing", "float"), Column("result", "Result"),
         Column("concept", "Concept"), Column("accession", "Accession")],
        entity=data.entity,
    )
    filed = _filed(ctx, companies.resolve(company), data, newest, table)
    for row, key, cell in stated:
        accession = cell.accessions[0]
        if accession not in filed:
            continue
        concept = cell.concept or kinds[key].concepts[0]
        found: list[float] = []
        if _WORKED_OUT & set(cell.flags):
            result = "calculated"
        elif "own_line" in cell.flags:
            found = filed[accession].amounts(cell.start, cell.end)
            found = [v for v in found if instance.same(cell.value, v)]
            result = "match" if found else "calculated"
        else:
            # A cell that does not name its concept may be from any of the line's.
            names = [cell.concept] if cell.concept else kinds[key].concepts
            for name in names:
                if found := filed[accession].of(name, cell.start, cell.end):
                    concept = name
                    if any(instance.same(cell.value, v) for v in found):
                        break
            if not found and kinds[key].kind == "begin":
                found = filed[accession].of(concept, row.start, row.end, opening=True)
            result = ("absent" if not found else
                      "match" if any(instance.same(cell.value, v) for v in found) else "differs")
        table.add_row(
            f"{row.key}:{key}",
            {"period": row.key, "line": key, "shown": cell.value, "result": result,
             "filed": min(found, key=lambda v: abs(abs(v) - abs(cell.value))) if found else None,
             "concept": concept, "accession": accession},
            src=[i for i in (data.source(table, accession),) if i is not None],
        )
    return table
