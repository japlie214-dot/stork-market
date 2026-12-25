"""The figures of an HTML table and what stands over each, by where the cells really are.

edgartools reads the tables of an earnings release well, but of a heading in two
rows, or one that starts a column late, it may put the words over the wrong
figures: ExxonMobil's third quarter came out as its year to date, Deere's eliminations
as its bank, and MetLife's $0.67 a share, in a table in millions, as $670,000.
"""

from __future__ import annotations

import re
from typing import Any, NamedTuple

from rustbar_edgar.clean import prose, values

_YEAR = re.compile(r"^(?:FY|CY)?\s*(?:19|20)\d\d\s*[A-Za-z*()0-9]{0,3}$")
_NUMBER = re.compile(r"^[^\w]*(?:US|USD|RMB|NT|HK|EUR|GBP|C|A)?[^\w]*\d[\d,. ]*[^\w]*(?:%|x|pts?|bps?|pp|ppt)?[^\w]*$", re.I)
_DASH = re.compile(r"^[$€£¥(\s]*[–—-]+[)%\s]*$")


class Figure(NamedTuple):
    number: float | None
    heading: str | None
    text: str


Line = tuple[str, list[Figure]]
Table = list[Line]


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
    out: Table = []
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
            line.append(Figure(number(words), values.clean_text(" - ".join(over)) or None, words))
        out.append((label, line))
    return out


def every_table(html: str) -> list[Table]:
    """The figures of each innermost table of a document, in its order."""
    import lxml.html

    root = lxml.html.fromstring(html)
    inner = [t for t in root.iter("table") if not any(d is not t for d in t.iter("table"))]
    out: list[Table] = []
    for table in inner:
        if found := table_figures(table):
            out.append(_continued(out[-1], found) if out else found)
    return out


def _continued(
    before: Table, table: Table
) -> Table:
    """A table with no heading at all goes on from the one before, over the page's end,
    when the last full lines of both have as many figures."""
    if any(f.heading for _, line in table for f in line):
        return table
    wide = max(len(line) for _, line in before)
    if any(len(line) not in (0, wide) for _, line in table):
        return table
    above = next(line for _, line in reversed(before) if len(line) == wide)
    return [(label, [f._replace(heading=a.heading) for f, a in zip(line, above, strict=True)])
            for label, line in table]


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
