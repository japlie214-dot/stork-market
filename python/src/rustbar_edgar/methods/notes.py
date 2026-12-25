"""The notes to the financial statements, whole, and the footnotes on single figures.

edgartools finds the notes and picks each one's text among a filing's XBRL text
blocks; ``clean.prose`` turns that into markdown, for edgartools' own converters
drop or repeat figures of tables whose cells span columns unevenly.
"""

from __future__ import annotations

import re
from typing import Any

from rustbar_edgar import cache, company as companies, filings as provenance, guard
from rustbar_edgar.clean import names, prose, values
from rustbar_edgar.context import Context
from rustbar_edgar.dataset import document
from rustbar_edgar.errors import ServiceError, no_data, not_found
from rustbar_edgar.registry import Param, method

_FORMS = {"annual": ["10-K", "20-F", "40-F"], "quarterly": ["10-Q"]}
#: Shown beside a note: the lines of the statements it is about.
_MOST_LINES = 8
_LEAD = re.compile(r"^(?:notes?\s+)?\d{1,2}\s*[.:–—-]\s*", re.I)
#: Stays in capitals when the rest of a title is lowered.
_SHORT = re.compile(r"^\W*(?:U\.?S\.?|U\.?K\.?|EU|IFRSs?|IASB?|GAAP|EPS|ESOP|LLC|R&D|COVID.*|[IVX]{2,})\W*$")
#: Filed among the notes, though about the board's trading plans and the like.
_NOT_NOTES = re.compile(r"insider trading|pay vs|cybersecurity|award timing|erroneously awarded", re.I)


def _title(text: str | None) -> str:
    # SEC's summary of a filing writes each byte of a curly apostrophe or dash as "?".
    text = re.sub(r"(?<=\w)\?{3}(?=s?\b|\s)", "’", text or "").replace(" ??? ", " – ")
    title = _LEAD.sub("", values.clean_text(text) or "")
    # Only shouting is lowered: "PROPERTY, PLANT AND EQUIPMENT", not "EPS".
    letters = [ch for ch in title if ch.isalpha()]
    if len(title) > 6 and sum(ch.isupper() for ch in letters) > 0.9 * len(letters):
        words = [w if _SHORT.search(w) else w.lower() for w in title.split(" ")]
        title = " ".join(words)
        title = title[0].upper() + title[1:]
    return title


def _marks(xbrl: Any) -> str:
    """The footnotes tied to single figures, with the figures they stand on."""
    rows = []
    for item in xbrl._facts.values():
        for mark in item.footnotes:
            note = xbrl.footnotes.get(mark)
            context = xbrl.contexts.get(item.context_ref)
            text = values.clean_text(getattr(note, "text", None))
            if not text or context is None:
                continue
            element = xbrl.element_catalog.get(item.element_id.replace(":", "_", 1))
            labels = getattr(element, "labels", None) or {}
            label = next((v for k, v in labels.items() if k.endswith("/label")), None)
            label = label or item.element_id.replace("_", ":", 1).partition(":")[2]
            of = ", ".join(m.replace("_", ":", 1).partition(":")[2].removesuffix("Member")
                           for m in context.dimensions.values())
            number = item.numeric_value
            shown = f"{number:,.10g}" if number is not None else (values.clean_text(item.value) or "")[:60]
            if number is not None and float(number).is_integer():
                shown = f"{int(number):,}"
            when = context.period.get("endDate") or context.period.get("instant") or ""
            rows.append((text, f"{label}{f' ({of})' if of else ''}", when, shown))
    found: dict[str, list[tuple[str, str, str]]] = {}
    for text, label, when, shown in rows:
        if (label, when, shown) not in found.setdefault(text, []):
            found[text].append((label, when, shown))
    parts = []
    for text, figures in found.items():
        lines = [f"| {a.replace('|', '/')} | {b} | {c} |" for a, b, c in sorted(figures, reverse=True)]
        parts.append("\n\n".join([
            text, "\n".join(["| Figure | Date | Value |", "| --- | --- | --- |", *lines])]))
    return "\n\n".join(parts)


def _letters(text: str) -> str:
    return "".join(ch for ch in text if ch.isalnum())


def _left_out(note: Any, body: str) -> list[str]:
    """Policies tagged beside a note, not in it, as Workday's on impairment."""
    held, out = _letters(body), []
    for child in getattr(note, "policies", None) or ():
        for block in child.text_blocks(True):
            text = prose.markdown(block.text or "")
            lines = [x for x in (_letters(line) for line in text.split("\n")) if x]
            # A policy is stitched from pieces: any of them there means it is.
            if lines and not any(x[:60] in held for x in lines if len(x) > 40):
                out.append(text)
    return out


def note_sections(notes: Any, xbrl: Any) -> list[tuple[str, str, str]]:
    """``(id, title, markdown)`` of each note with text, then the footnotes on figures."""
    out = []
    for note in notes:
        title = _title(note.title)
        if _NOT_NOTES.search(title):
            continue
        body = prose.markdown(note.html or "")
        if not body:
            continue
        body = "\n\n".join([body, *_left_out(note, body)])
        lines = [values.clean_text(x) or "" for x in note.expands]
        about = list(dict.fromkeys(x for x in lines if x))
        if about:
            rest = f" +{len(about) - _MOST_LINES}" if len(about) > _MOST_LINES else ""
            body = f"→ {'; '.join(about[:_MOST_LINES])}{rest}\n\n{body}"
        out.append((f"note-{len(out) + 1}", title or f"Note {len(out) + 1}", body))
    if marks := _marks(xbrl):
        out.append(("marks", "Footnotes on single figures", marks))
    return out


@method(
    "notes",
    title="Notes to the financial statements",
    params=[
        Param("company", "company", required=True, description="ticker, CIK or name"),
        Param("period", default="annual", choices=("annual", "quarterly")),
        Param("accession", "accession", description="this report instead of the newest"),
    ],
    forms=["10-K", "10-Q", "20-F", "40-F"],
    cache=cache.LIST,
)
def notes(ctx: Context, company: str, period: str, accession: str | None = None) -> dict[str, object]:
    if not guard.documents_allowed():
        raise ServiceError(
            "identity",
            "Notes are read from the filing itself, and SEC wants a contact name and "
            "e-mail before it serves documents. Set them in Settings, under Data source.",
        )
    from edgar.xbrl import XBRL
    from edgar.xbrl.notes import Notes

    found = companies.resolve(company)
    name = companies.entity_of(found)["name"]
    if accession:
        filing = provenance.get_filing(accession)
        if filing.cik != found.cik or filing.form.partition("/")[0] not in _FORMS[period]:
            raise not_found(f"{accession} is no {' or '.join(_FORMS[period])} of {name}")
    else:
        listed = found.get_filings(form=_FORMS[period], amendments=False, trigger_full_load=False)
        filing = None if listed is None else listed.latest()
    if filing is None:
        raise no_data(f"{name} has no {' or '.join(_FORMS[period])}")
    ctx.progress(1, 2, f"{filing.form} {names.accession(filing.accession_no)}")

    def build() -> list[list[str]]:
        xbrl = XBRL.from_filing(filing)
        if xbrl is None:
            raise no_data(f"{filing.accession_no} has no XBRL")
        summary = None
        try:
            summary = filing.sgml().filing_summary
        except Exception:  # its order and parents only: the notes are in the XBRL
            ctx.check()
        found = Notes.from_xbrl(xbrl, filing_summary=summary)
        sections = note_sections(found, xbrl)
        if not sections and summary is not None:
            sections = note_sections(Notes.from_xbrl(xbrl), xbrl)
        return [list(s) for s in sections]

    sections = ctx.cached(["notes", 3, filing.accession_no], build)
    if not sections:
        raise no_data(f"The {filing.form} filed {filing.filing_date} holds no notes as XBRL text")
    return document(f"{name} {filing.form}, notes to the financial statements",
                    [tuple(s) for s in sections], provenance.source_of(filing))
