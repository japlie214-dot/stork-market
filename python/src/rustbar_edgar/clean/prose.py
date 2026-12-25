"""A filing's HTML as markdown with nothing lost: its paragraphs, lists and tables.

edgartools' own converters drop or repeat figures where a table's cells span
columns unevenly, which in the notes to a bank's statements is most tables. Here
every cell lands once: a table is laid on its real grid, the cells that hold only
``$``, ``(`` or ``%`` join their figure, and columns no row uses go.
"""

from __future__ import annotations

import re
from typing import Any

from rustbar_edgar.clean.values import clean_markdown

_BLOCKS = frozenset("p div h1 h2 h3 h4 h5 h6 ul ol li section article table tr hr center "
                    "blockquote dl dt dd pre body html".split())
_BEFORE = re.compile(r"^(?:[(\[]?\s*(?:[A-Z]{0,3}[$€£¥₩₹]|[A-Z]{3}|RMB|Rp|R\$|CHF)?\s*[(\[]?)$")
_AFTER = re.compile(r"^(?:[)\]]?\s*%?\s*[)\]]?|bps?|pts?|x)$")
_FIGURE = re.compile(r"[\d—–-]")
_BULLET = re.compile(r"^(?:[•●◦▪■·*o–-]|\(?[a-zA-Z0-9]{1,4}[.)])$")
_RAISED = str.maketrans("0123456789", "⁰¹²³⁴⁵⁶⁷⁸⁹")
_BOLD = re.compile(r"font-weight:\s*(?:bold|[6-9]00)", re.I)
_HIDDEN = re.compile(r"display:\s*none", re.I)
_SUPER = re.compile(r"vertical-align:\s*(?:super|text-top)|(?<![-\w])top:\s*-", re.I)


def _tag(node: Any) -> str:
    return node.tag.rpartition("}")[2].rpartition(":")[2].lower() if isinstance(node.tag, str) else ""


def _raised(text: str) -> str:
    """A footnote's mark kept apart from the figure it stands on: 1,234 and 1 are not 12341."""
    text = " ".join(text.split())
    if re.fullmatch(r"[\d, ]+", text):
        return text.translate(_RAISED)
    return f" {text}" if text else ""


def _inline(node: Any, out: list[str]) -> None:
    """The words of a node and what is in it, a line break where a block starts or ends."""
    tag = _tag(node)
    if not tag or _HIDDEN.search(node.get("style") or ""):
        return
    if tag == "sup" or _SUPER.search(node.get("style") or ""):
        words = "".join(node.itertext())
        # Whole sentences are raised by some filers' tools; a mark is short.
        out.append(_raised(words) if len(words.strip()) <= 12 else words)
        return
    if tag == "br":
        out.append("\n")
        return
    apart = tag in _BLOCKS or tag in ("td", "th")
    if apart:
        out.append("\n")
    out.append(node.text or "")
    for child in node:
        _inline(child, out)
        out.append(child.tail or "")
    if apart:
        out.append("\n")


def _words(node: Any) -> str:
    out: list[str] = []
    _inline(node, out)
    # Deere sets every empty cell with a space of no width.
    return " ".join("".join(out).replace("\u200b", "").replace("\ufeff", "").split())


def _span(cell: Any, name: str) -> int:
    try:
        return max(1, min(int(cell.get(name) or 1), 200))
    except ValueError:
        return 1


def grid(table: Any) -> list[list[tuple[int, int, str]]]:
    """Each row's filled cells as ``(first column, end column, words)``."""
    rows: list[list[tuple[int, int, str]]] = []
    held: dict[int, int] = {}  # column -> rows it is still taken for by a cell above
    for line in table.iter():
        if _tag(line) != "tr" or next(a for a in line.iterancestors() if _tag(a) == "table") is not table:
            continue
        at, cells, taken = 0, [], dict(held)
        for cell in line:
            # A cell that is not shown takes no room: Coca-Cola's tables have three in a row.
            if _tag(cell) not in ("td", "th") or _HIDDEN.search(cell.get("style") or ""):
                continue
            while taken.get(at):
                at += 1
            wide, deep = _span(cell, "colspan"), _span(cell, "rowspan")
            if words := _words(cell):
                cells.append((at, at + wide, words))
            if deep > 1:
                held.update({c: max(held.get(c, 0), deep) for c in range(at, at + wide)})
            at += wide
        held = {c: n - 1 for c, n in held.items() if n > 1}
        rows.append(cells)
    return [r for r in rows if r]


def joined(cells: list[tuple[int, int, str]]) -> list[tuple[int, int, str]]:
    """``$`` ``(1,234`` ``)`` ``%`` in cells of their own, as one figure."""
    out: list[tuple[int, int, str]] = []
    sign: tuple[int, str] | None = None
    for start, end, words in cells:
        if sign and not _FIGURE.search(words):
            out.append((sign[0], sign[0] + 1, sign[1]))
            sign = None
        if sign:
            start, words, sign = sign[0], f"{sign[1]}{words}", None
        if out and _AFTER.match(words) and _FIGURE.search(out[-1][2]):
            first, _, before = out[-1]
            gap = " " if words[0].isalpha() else ""
            out[-1] = (first, end, f"{before}{gap}{words}")
        elif _BEFORE.match(words) and cells[-1][0] != start and not words.isalpha():
            sign = (start, words)
        else:
            out.append((start, end, words))
    if sign:
        out.append((sign[0], sign[0] + 1, sign[1]))
    return out


def _columns(rows: list[list[tuple[int, int, str]]]) -> list[tuple[int, int]]:
    """The columns a reader sees: the narrow cells that overlap make one; a heading
    over several does not make them one."""
    found: list[tuple[int, int]] = []
    for start, end in sorted({(s, e) for r in rows for s, e, _ in r}, key=lambda c: (c[1] - c[0], c)):
        over = [c for c in found if c[0] < end and start < c[1]]
        if len(over) > 1:
            continue
        for old in over:
            found.remove(old)
            start, end = min(start, old[0]), max(end, old[1])
            # Growing must not swallow a neighbour.
            others = [c for c in found if c[0] < end and start < c[1]]
            if others:
                start, end = old
        found.append((start, end))
    return sorted(found)


def _table(node: Any) -> str:
    rows = [joined(r) for r in grid(node)]
    if not rows:
        return ""
    columns = _columns(rows)
    if len(columns) == 1 or all(len(r) == 1 for r in rows):
        return "\n\n".join(words for r in rows for _, _, words in r)
    if len(columns) == 2 and all(len(r) == 1 or _BULLET.match(r[0][2]) for r in rows):
        # A list laid out as a table.
        return "\n".join(
            f"- {r[1][2]}" if len(r) > 1 and not r[0][2][0].isalnum() and r[0][2][0] != "("
            else " ".join(w for _, _, w in r) for r in rows)
    lines = []
    for cells in rows:
        line = [""] * len(columns)
        for start, end, words in cells:
            at = next((i for i, c in enumerate(columns) if c[0] < end and start < c[1]), 0)
            line[at] = f"{line[at]} {words}".strip()
        lines.append("| " + " | ".join(w.replace("|", "/") for w in line) + " |")
    lines.insert(1, "|" + " --- |" * len(columns))
    return "\n".join(lines)


def _bold(node: Any, words: str) -> bool:
    """Whether all of a paragraph is in bold type."""
    bold = "".join(
        "".join(n.itertext()) for n in node.iter()
        if (_tag(n) in ("b", "strong") or _BOLD.search(n.get("style") or ""))
        and not any(_tag(a) in ("b", "strong") or _BOLD.search(a.get("style") or "")
                    for a in n.iterancestors() if a is not node.getparent()))
    return len("".join(bold.split())) >= len("".join(words.split()))


def _walk(node: Any, out: list[str]) -> None:
    line: list[str] = []

    def flush(owner: Any = None) -> None:
        for part in "".join(line).split("\n"):
            if words := " ".join(part.split()):
                heading = owner is not None and len(words) <= 120 and _bold(owner, words)
                out.append(f"### {words}" if heading else words)
        line.clear()

    line.append(node.text or "")
    for child in node:
        tag = _tag(child)
        if _HIDDEN.search(child.get("style") or "") if tag else False:
            pass
        elif tag == "table":
            flush()
            out.append(_table(child))
        elif tag in ("ul", "ol"):
            flush()
            items = [w for li in child if (w := _words(li))]
            out.append("\n".join(f"- {w}" for w in items))
        elif tag in _BLOCKS or (tag and any(_tag(n) in _BLOCKS for n in child.iterdescendants())):
            flush()
            _walk(child, out)
        else:
            _inline(child, line)
        line.append(child.tail or "")
    flush(node if len(out) == 0 or _tag(node) != "body" else None)


_PLACED = re.compile(r"position:\s*(?:var|absolute|relative)")


def _whole_paragraphs(lines: list[str]) -> list[str]:
    """Paragraphs out of the lines of a page: a filing made from a PDF, as TSMC's, places
    every printed line by itself."""
    out: list[str] = []
    for line in lines:
        before = out[-1] if out else ""
        goes_on = before and before[-1] not in ".:;!?" and (
            len(before) >= 80 or (line[0].islower() and len(before) >= 30))
        if before and not _BULLET.match(line.split(" ")[0]) and not line.startswith(("|", "#", "- ")) \
                and not before.startswith(("|", "#", "- ")) and "\n" not in line and goes_on:
            out[-1] = before + ("" if re.search(r"\w-$", before) else " ") + line
        else:
            out.append(line)
    return out


def markdown(html: str) -> str:
    """The HTML of a note, or any part of a filing, as markdown."""
    import lxml.html

    if not html or not html.strip():
        return ""
    root = lxml.html.fromstring(f"<html><body>{html}</body></html>")
    out: list[str] = []
    _walk(root.find("body") if root.find("body") is not None else root, out)
    out = [part for part in out if part]
    if len(_PLACED.findall(html)) > 10:
        out = _whole_paragraphs(out)
    return clean_markdown("\n\n".join(out))
