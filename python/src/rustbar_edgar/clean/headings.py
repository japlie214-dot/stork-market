"""The figures of an HTML table and what stands over each, by where the cells really are.

edgartools reads the tables of an earnings release well, but of a heading in two
rows, or one that starts a column late, it may put the words over the wrong
figures: ExxonMobil's third quarter came out as its year to date, Deere's eliminations
as its bank, and MetLife's $0.67 a share, in a table in millions, as $670,000.
"""

from __future__ import annotations

import re
from datetime import date
from typing import Any, NamedTuple

from rustbar_edgar.clean import prose, values

_YEAR = re.compile(r"^(?:FY|CY)?\s*(?:19|20)\d\d\s*[A-Za-z*()0-9]{0,3}$")
_NUMBER = re.compile(r"^[^\w]*(?:US|USD|RMB|NT|HK|EUR|GBP|C|A)?[^\w]*\d[\d,. ]*[^\w]*(?:%|x|pts?|bps?|pp|ppt)?[^\w]*$", re.I)
_DASH = re.compile(r"^[$€£¥(\s]*[–—-]+[)%\s]*$")


class Figure(NamedTuple):
    number: float | None
    heading: str | None
    text: str
    #: The columns it stands in.
    place: tuple[int, int] = (0, 0)


Line = tuple[str, list[Figure]]


class Table(list[Line]):
    """A table's lines, and what it says of its amounts."""

    #: "millions", when the table or the words right over it say so.
    scale: str | None = None
    #: Whether any of its figures has the sign of a currency.
    money: bool = False


_SCALE = re.compile(r"(?:\bin|\(|\bof|[$€£¥])\s*(?:US\s*)?(?:dollars?\s+)?(?:in\s+)?(thousand|million|billion)s?\b"
                    r"|\b(thousand|million|billion)s\s+(?:of|except|unless)\b", re.I)
_CURRENCY = re.compile(r"[$€£¥₩₹]|\b(?:USD|EUR|RMB|NT)\b")
_PERIOD = re.compile(
    r"(?:(?:for|as of|as at|at)\s+)?(?:the\s+)?(?:(?:three|six|nine|twelve|thirteen|\d{1,2})[- ](?:(?:fiscal\s+)?(?=months?|weeks?)))?"
    r"(?:(?:year|quarter|period|months?|weeks?)[- ]ended\s+)?"
    r"(?:(?:January|February|March|April|May|June|July|August|September|October|November|December)\s+\d{1,2},?\s+20\d\d"
    r"|(?:first|second|third|fourth)[- ]quarter(?:\s+of)?(?:\s+fiscal)?(?:\s+year)?\s+20\d\d|[1-4]Q\s?(?:20)?\d\d|Q[1-4]\s+(?:FY\s?)?(?:20)?\d\d)",
    re.I)
#: Words that tell a time: a heading with none of them is of the table's own period.
_TIMED = re.compile(r"\b(?:19|20)\d\d\b|\bQ[1-4]\b|\b[1-4]Q|\bFY|\b(?:months?|weeks?|quarter|year|YTD|LTM|TTM|Jan|Feb|Mar|Apr"
                    r"|May|Jun|Jul|Aug|Sep|Oct|Nov|Dec)", re.I)
#: A small whole number standing alone: a footnote's, where nothing says it is a figure.
_MARK = re.compile(r"^\(?\d{1,2}\)?$")


def number(text: str) -> float | None:
    """A cell's figure, a dash being none."""
    found = values.parse_number(re.sub(r"[%¹²³⁴⁵⁶⁷⁸⁹⁰]|\s*(?:pts?|bps?|ppt?|x)\b", "", text))
    return None if found is None else float(found)


def _is_figure(text: str) -> bool:
    if _YEAR.match(text.strip()):
        return False
    return bool(_NUMBER.match(text) or _DASH.match(text))


def _label_column(rows: list[list[tuple[int, int, str]]]) -> tuple[int, int]:
    """Where the lines' names stand: at the left, but in the middle of ExxonMobil's tables."""
    count: dict[int, int] = {}
    ends: dict[int, int] = {}
    figures = []
    for cells in rows:
        there = [c for c in cells if _is_figure(c[2])]
        figures += there
        named = [c for c in cells if not _is_figure(c[2]) and re.search(r"[A-Za-z]{2}", c[2])]
        if there and named:
            start, end, _ = named[0]
            count[start] = count.get(start, 0) + 1
            ends[start] = min(end, ends.get(start, end))
    if not count:
        return -1, 0
    left = max(count, key=lambda c: (count[c], -c))
    # A name may be set in several columns, the later ones empty but for a longer name.
    right = min((c[0] for c in figures if c[0] > left), default=ends[left])
    return left, max(left + 1, min(right, ends[left]))


def table_figures(node: Any) -> Table:
    """``(label, [(figure, heading)])`` for every row of a table that has figures."""
    out = Table()
    heads: list[list[tuple[int, int, str]]] = []
    plain = prose.grid(node)
    rows = [prose.joined(r) for r in plain]
    left, right = _label_column(rows)
    in_data = False
    for cells, apart in zip(rows, plain, strict=True):
        # The words at the left are the line's own; so is a title over the whole table.
        own = [c for c in cells if c[0] < right and left < c[1] and not _is_figure(c[2])]
        rest = [c for c in cells if c not in own]
        if not rest:
            continue
        if not any(_is_figure(c[2]) for c in rest):
            if in_data:
                heads, in_data = [], False
            words = [(a, b, re.sub(r"[¹²³⁴⁵⁶⁷⁸⁹⁰]", "", w)) for a, b, w in apart
                     if not (a < right and left < b)]
            # A remark under a table is no heading, nor is a rule or a lone sign.
            heads.append([c for c in words if len(c[2]) <= 90 and re.search(r"[A-Za-z0-9%$]", c[2])])
            continue
        in_data = True
        label = " ".join(c[2] for c in own)
        line = []
        for start, end, words in rest:
            if not _is_figure(words):
                continue
            over: list[str] = []
            for head in filter(None, heads):
                best = max(head, key=lambda h: min(h[1], end) - max(h[0], start))
                if min(best[1], end) > max(best[0], start) and best[2] not in over:
                    over.append(best[2])
            line.append(Figure(number(words), values.clean_text(" - ".join(over)) or None, words, (start, end)))
        out.append((label, line))
    return out


def every_table(html: str) -> list[Table]:
    """The figures of each innermost table of a document, in its order."""
    import lxml.html

    root = lxml.html.fromstring(html)
    inner = [t for t in root.iter("table") if not any(d is not t for d in t.iter("table"))]
    out: list[Table] = []
    for node in inner:
        found = _without_marks(table_figures(node))
        if not any(line for _, line in found):
            continue
        above = _above(node)
        if out and len(" ".join(above)) < 200:
            found = _continued(out[-1], found)
        lead = _lead(node, above)
        if not any(f.heading for _, line in found for f in line):
            found = _under(found, lead)
        elif lead and not any(_TIMED.search(f.heading or "") for _, line in found for f in line):
            found = _like(found, [
                (label, line if _TIMED.search(label) else
                 [f._replace(heading=f"{lead} - {f.heading}" if f.heading else None) for f in line])
                for label, line in found])
        words = " ".join(node.itertext())
        found.money = bool(_CURRENCY.search(words))
        found.scale = next((m[1] or m[2] for text in (words, *above) if (m := _SCALE.search(text))), None)
        found.scale = found.scale and found.scale.lower() + "s"
        out.append(found)
    return out


def _above(node: Any, most: int = 4) -> list[str]:
    """The last words before a table, nearest first, as far as the table before it."""
    out: list[str] = []
    at = node
    while at is not None and len(out) < most:
        before = at.getprevious()
        if before is None:
            at = at.getparent()
            continue
        at = before
        if not isinstance(at.tag, str):
            continue
        if at.tag == "table" or at.find(".//table") is not None:
            break
        if words := " ".join(at.text_content().split()):
            out.append(words)
    return out


_MONTHS = {m: n for n, m in enumerate(
    "jan feb mar apr may jun jul aug sep oct nov dec".split(), 1)}
_DAY = re.compile(r"\b(jan|feb|mar|apr|may|jun|jul|aug|sep|oct|nov|dec)[a-z]*\.?[\s-]*(\d{1,2})\b", re.I)
_SPAN = re.compile(r"\b(three|six|nine|twelve|\d{1,2})[\s-]*(months?|weeks?)\b|\b(?:fiscal\s+)?(year)s?[\s-]+ended", re.I)
_WORDS = {"three": 3, "six": 6, "nine": 9, "twelve": 12}


def period_of(heading: str | None) -> tuple[date, int | None] | None:
    """The one period a heading names: its last day and about how many days it has."""
    days = set(_DAY.findall(heading or ""))
    years = set(re.findall(r"\b20\d\d\b", heading or ""))
    if len(days) != 1 or len(years) != 1:
        return None
    month, day = days.pop()
    try:
        end = date(int(years.pop()), _MONTHS[month.lower()], int(day))
    except ValueError:
        return None
    spans = {(a.lower(), b.lower()[:4], c) for a, b, c in _SPAN.findall(heading or "")}
    if len(spans) != 1:
        return (end, None) if not spans else None
    many, unit, year = spans.pop()
    if year:
        return end, 365
    count = _WORDS.get(many) or int(many)
    return end, count * 7 if unit == "week" else round(count * 30.4)


def _lead(node: Any, above: list[str]) -> str | None:
    """The period a table without headings is of: its title's, or that of the words over it."""
    for cells in prose.grid(node):
        if len(cells) > 1 or _is_figure(cells[0][2]):
            break
        if found := _PERIOD.search(cells[0][2]):
            return found[0].strip()
    for text in above[:2]:
        if found := list(_PERIOD.finditer(text)):
            return found[-1][0].strip()
    return None


def _like(table: Table, lines: list[Line]) -> Table:
    out = Table(lines)
    out.scale, out.money = table.scale, table.money
    return out


def _under(table: Table, heading: str | None) -> Table:
    """One heading for all, where each line has one figure or its own name for the rest."""
    if not heading or any(sum(f.number is not None for f in line) > 1 for _, line in table):
        return table
    return _like(table, [(label, [f._replace(heading=heading) for f in line]) for label, line in table])


def _without_marks(table: Table) -> Table:
    """Without the numbers of footnotes, which Caterpillar sets small in cells of their own."""
    headed = any(f.heading for _, line in table for f in line)
    alone = [line[0].text for _, line in table if len(line) == 1]
    # "1 Elimination of ...", "2 Elimination of ...": the notes themselves.
    listed = len(alone) == len(table) and alone and all(_MARK.match(t) for t in alone) and (
        [int(t.strip("()")) for t in alone] == list(range(int(alone[0].strip("()")), int(alone[0].strip("()")) + len(alone))))
    if listed and int(alone[0].strip("()")) <= 1:
        return _like(table, [])
    if not headed:
        return table
    return _like(table, [
        (label, [f for f in line if f.heading or not _MARK.match(f.text)]) for label, line in table])


def _continued(before: Table, table: Table) -> Table:
    """A table with no heading at all goes on from the one before, over the page's end,
    when its figures stand in columns that had one there, or its lines have as many."""
    if any(f.heading for _, line in table for f in line):
        return table
    headed = {f.place: f.heading for _, line in before for f in line if f.heading}

    def over(figure: Figure) -> str | None:
        start, end = figure.place
        return next((h for (a, b), h in headed.items() if a < end and start < b), None)

    as_wide = max(len(line) for _, line in table) >= max(len(line) for _, line in before)
    if headed and as_wide and all(over(f) for _, line in table for f in line):
        return _like(table, [(label, [f._replace(heading=over(f)) for f in line]) for label, line in table])
    wide = max(len(line) for _, line in before)
    if wide < 2 or any(len(line) not in (0, wide) for _, line in table):
        return table
    above = next(line for _, line in reversed(before) if len(line) == wide)
    return _like(table, [(label, [f._replace(heading=a.heading) for f, a in zip(line, above, strict=True)])
                         for label, line in table if line])


def _aligned(line: list[float], figures: list[Figure]) -> bool:
    """Whether all of a row's figures are in ``figures``, in that order, signs apart."""
    rest = iter(abs(f.number) for f in figures if f.number is not None)
    return all(any(abs(have - abs(want)) <= 1e-9 * max(1.0, have) for have in rest) for want in line)


def match(rows: list[list[float]], tables: list[Table], after: int = 0) -> tuple[int | None, dict[int, int]]:
    """``(the table these rows are, {its line: the row})``, None where no line is alike."""
    best: tuple[int | None, dict[int, int]] = (None, {})
    for order in [*range(after, len(tables)), *range(after)]:
        found: dict[int, int] = {}
        at = 0
        for position, row in enumerate(rows):
            line = next((i for i in range(at, len(tables[order]))
                         if row and _aligned(row, tables[order][i][1])), None)
            if line is not None:
                found[line] = position
                at = line + 1
        if len(found) > len(best[1]):
            best = (order, found)
    return best
