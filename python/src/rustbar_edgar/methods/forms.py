"""Which SEC forms can be read, and by which method."""

from __future__ import annotations

from rustbar_edgar import cache
from rustbar_edgar.context import Context
from rustbar_edgar.dataset import Column, Dataset
from rustbar_edgar.registry import REGISTRY, Param, method

#: The forms edgartools has a parser for (``Filing.obj()``). It keeps them in a
#: local table that cannot be listed; a test checks these against it.
PARSED_FORMS = (
    "6-K 8-K 10-Q 10-K 10-D ABS-EE 20-F 40-F 13F-HR 144 MA-I 3 4 5 EFFECT D C C-U C-AR "
    "C-TR NPORT-P NPORT-EX N-MFP2 N-MFP3 N-CEN N-CSR N-CSRS N-PX DEFA14A DEFM14A DEFC14A "
    "DEFN14A DFAN14A DEFR14A DFRN14A PREC14A PREN14A PREM14A S-1 F-1 S-3 S-3ASR S-3D S-3DPOS "
    "F-3 F-3ASR S-4 F-4 424B1 424B2 424B3 424B4 424B5 424B7 424B8 CORRESP UPLOAD DRS X-17A-5 "
    "TA-1 TA-2 TA-W MA MA-W CFPORTAL SBSE SBSE-A SBSE-W ATS-N-C ATS-N ATS-N-W 24F-2NT 497K"
).split() + ["SCHEDULE 13D", "SC 13D", "SCHEDULE 13G", "SC 13G", "SC 14D9", "DEF 14A", "PRE 14A"]


def _methods_by_form() -> dict[str, list[str]]:
    found: dict[str, list[str]] = {}
    for name, entry in sorted(REGISTRY.items()):
        for form in entry.forms:
            found.setdefault(form.upper(), []).append(name)
    return found


@method(
    "forms",
    title="Supported forms",
    params=[
        Param("query", description="part of a form code or its description"),
        Param("all", "bool", default=False, description="every SEC form, parsed or not"),
    ],
    cache=cache.DAY,
)
def forms(ctx: Context, query: str | None, **options: object) -> Dataset:
    from edgar import _get_obj_info
    from edgar.reference.forms import sec_form_data

    described = {
        str(code).strip().upper(): str(text).strip()
        for code, text in zip(sec_form_data["Form"], sec_form_data["Description"])
    }
    handled = _methods_by_form()
    codes = {*PARSED_FORMS, *handled}
    if options["all"]:
        codes |= set(described)

    table = Dataset(
        "forms",
        "Supported forms",
        [
            Column("form", "Form"),
            Column("description", "Description"),
            Column("data_object", "Parsed as"),
            Column("parsed", "Parsed", "bool"),
            Column("methods", "Methods"),
        ],
    )
    needle = query.casefold() if query else None
    for code in sorted(codes):
        parsed, object_name, meaning = _get_obj_info(code)
        text = described.get(code) or meaning
        if needle and needle not in code.casefold() and needle not in (text or "").casefold():
            continue
        table.add_row(
            code,
            {
                "form": code,
                "description": text,
                "data_object": object_name,
                "parsed": parsed,
                "methods": ", ".join(handled.get(code, ())),
            },
        )
    return table
