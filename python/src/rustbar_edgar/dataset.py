"""The one table shape every method answers with, and its two companions.

Values are cleaned by their column's type as rows are added, so a method can
hand over whatever edgartools gave it. Rules that touched something are counted
in ``cleaning``.
"""

from __future__ import annotations

from collections.abc import Iterable, Mapping, Sequence
from dataclasses import dataclass
from typing import Any

from rustbar_edgar.clean import checks as checking
from rustbar_edgar.clean import names, values

SCHEMA = 1
COLUMN_TYPES = frozenset(
    "text int float bool date datetime money shares percent ratio per_share url".split()
)
_NUMERIC = frozenset({"float", "money", "shares", "percent", "ratio", "per_share"})


@dataclass(frozen=True)
class Column:
    key: str
    label: str
    type: str = "text"
    unit: str | None = None
    group: str | None = None
    description: str | None = None
    #: The XBRL concept behind a mapped column, and the filer's own name for it.
    concept: str | None = None
    filer_label: str | None = None

    def __post_init__(self) -> None:
        if self.type not in COLUMN_TYPES:
            raise ValueError(f"column {self.key}: unknown type {self.type!r}")

    def to_dict(self) -> dict[str, object]:
        out: dict[str, object] = {
            "key": self.key,
            "label": self.label,
            "type": self.type,
            "unit": self.unit,
            "group": self.group,
            "description": self.description,
        }
        if self.concept:
            out["concept"] = self.concept
        if self.filer_label:
            out["filer_label"] = self.filer_label
        return out


def source(
    accession: Any, form: Any = None, filed: Any = None, period: Any = None, url: Any = None
) -> dict[str, str | None]:
    """A filing a row came from."""
    return {
        "accession": names.accession(accession) or values.clean_text(accession),
        "form": values.clean_text(form),
        "filed": values.parse_date(filed),
        "period": values.parse_date(period),
        "url": _url(url),
    }


def entity(
    cik: Any, name: Any, tickers: Iterable[Any] = (), exchanges: Iterable[Any] = ()
) -> dict[str, object]:
    """The company a dataset is about."""
    spelled = [t for t in dict.fromkeys(names.ticker(t) for t in tickers) if t]
    markets = [e for e in dict.fromkeys(values.clean_text(e) for e in exchanges) if e]
    return {
        "cik": names.cik10(cik),
        "name": names.firm_name(name),
        "tickers": spelled,
        "exchanges": markets,
    }


def _url(value: Any) -> str | None:
    text = values.clean_text(value)
    if text is None or " " in text or not text.lower().startswith(("https://", "http://")):
        return None
    return text


def _convert(value: Any, kind: str) -> Any:
    match kind:
        case "text":
            return values.clean_text(value)
        case "int":
            return values.parse_int(value)
        case "bool":
            return values.parse_bool(value)
        case "date":
            return values.parse_date(value)
        case "datetime":
            return values.parse_datetime(value)
        case "url":
            return _url(value)
        case "percent":
            # A number is already a fraction; only "25%" text is scaled.
            return values.parse_percent(value, written="fraction")
        case _:
            return values.parse_number(value)


class Dataset:
    """Build one table; ``to_dict`` is the wire form."""

    def __init__(
        self,
        dataset: str,
        title: str,
        columns: Sequence[Column] = (),
        *,
        entity: Mapping[str, object] | None = None,
        currency: str | None = None,
    ) -> None:
        self.dataset = dataset
        self.title = title
        self.entity = entity
        self.currency = currency
        self.columns: list[Column] = []
        self.rows: list[dict[str, Any]] = []
        self.sources: list[dict[str, str | None]] = []
        self.checks: list[dict[str, object]] = []
        self.warnings: list[str] = []
        #: Columns left out because no row has a value, and why.
        self.missing: list[dict[str, Any]] = []
        self.next: str | None = None
        self._cleaning: dict[tuple[str, str], int] = {}
        self._source_index: dict[tuple[str | None, str | None], int] = {}
        self._row_keys: dict[str, dict[str, Any]] = {}
        for column in columns:
            self.add_column(column)

    def add_column(self, column: Column) -> None:
        if any(c.key == column.key for c in self.columns):
            raise ValueError(f"duplicate column {column.key!r}")
        self.columns.append(column)
        for row in self.rows:
            row["values"].append(None)

    def column_keys(self) -> list[str]:
        return [c.key for c in self.columns]

    def source(
        self,
        accession: Any,
        form: Any = None,
        filed: Any = None,
        period: Any = None,
        url: Any = None,
    ) -> int:
        """The index of a filing in ``sources``, adding it the first time."""
        return self.add_source(source(accession, form, filed, period, url))

    def add_source(self, item: Mapping[str, str | None]) -> int:
        key = (item.get("accession"), item.get("url"))
        index = self._source_index.get(key)
        if index is None:
            index = self._source_index[key] = len(self.sources)
            self.sources.append(dict(item))
        return index

    def add_row(
        self,
        key: Any,
        row: Mapping[str, Any] | Sequence[Any],
        src: Iterable[int] = (),
        flags: Mapping[str, Iterable[str]] | None = None,
        cells: Mapping[str, Mapping[str, Any]] | None = None,
    ) -> str:
        """Add a row, converting each value to its column's type.

        A mapping may leave columns out (they are null). Row keys are unique:
        a repeat gets ``#2``, ``#3``. ``cells`` says of single values which
        filings they are from, or why they are blank.
        """
        if isinstance(row, Mapping):
            unknown = set(row) - set(self.column_keys())
            if unknown:
                raise ValueError(f"row {key!r} has values for no column: {sorted(unknown)}")
            given = [row.get(column.key) for column in self.columns]
        else:
            given = list(row)
            if len(given) != len(self.columns):
                raise ValueError(f"row {key!r} has {len(given)} values, not {len(self.columns)}")

        name = base = values.clean_text(key) or str(len(self.rows) + 1)
        repeat = 2
        while name in self._row_keys:
            name, repeat = f"{base}#{repeat}", repeat + 1

        clean = [self._clean(value, column) for value, column in zip(given, self.columns)]
        entry = {"key": name, "values": clean, "src": sorted(set(src)), "flags": {}}
        if cells:
            entry["cells"] = {column: dict(told) for column, told in cells.items()}
        self.rows.append(entry)
        self._row_keys[name] = entry
        for column, marks in (flags or {}).items():
            for mark in marks:
                self.flag(name, column, mark)
        return name

    def _clean(self, value: Any, column: Column) -> Any:
        result = _convert(value, column.type)
        if result is None:
            if value is not None:
                text = value.strip() if isinstance(value, str) else None
                # A blank is simply missing; anything else that vanished is counted.
                if text != "":
                    rule = "nulls" if values.is_null(value) else "unreadable"
                    self.cleaned(rule, 1, f"{column.key}: set to null")
        elif isinstance(value, str) and column.type not in ("text", "url"):
            if column.type not in ("date", "datetime") or result != value:
                self.cleaned("types", 1, f"{column.key}: text read as {column.type}")
        return result

    def flag(self, row_key: str, column: str, mark: str) -> None:
        """Mark one cell: ``restated``, ``derived``, ``suspect``, ..."""
        marks = self._row_keys[row_key]["flags"].setdefault(column, [])
        if mark not in marks:
            marks.append(mark)

    def cleaned(self, rule: str, count: int = 1, detail: str = "") -> None:
        """Record that a cleaning rule changed ``count`` things."""
        if count:
            self._cleaning[(rule, detail)] = self._cleaning.get((rule, detail), 0) + count

    def check(self, result: Mapping[str, object] | None) -> None:
        if result:
            self.checks.append(dict(result))

    def run_checks(self, identities: Iterable[checking.Identity] = checking.STANDARD) -> None:
        """Run accounting identities on every row."""
        rules = list(identities)
        keys = self.column_keys()
        for row in self.rows:
            found = checking.check_row(row["key"], dict(zip(keys, row["values"])), rules)
            self.checks.extend(found)

    def warn(self, message: str) -> None:
        if message not in self.warnings:
            self.warnings.append(message)

    def values_of(self, column: str) -> list[Any]:
        index = self.column_keys().index(column)
        return [row["values"][index] for row in self.rows]

    def drop_empty_columns(self, keep: Iterable[str] = ()) -> None:
        """Remove numeric columns no row has a value for."""
        kept = set(keep)
        live = [
            i
            for i, column in enumerate(self.columns)
            if column.key in kept
            or column.type not in _NUMERIC
            or any(row["values"][i] is not None for row in self.rows)
        ]
        for i, column in enumerate(self.columns):
            told = self.rows[0].get("cells", {}).get(column.key) if self.rows else None
            if i not in live and told:
                self.missing.append({"key": column.key, "label": column.label, **told})
        self.columns = [self.columns[i] for i in live]
        gone = {m["key"] for m in self.missing}
        for row in self.rows:
            for key in gone & row.get("cells", {}).keys():
                del row["cells"][key]
            row["values"] = [row["values"][i] for i in live]

    def to_dict(self) -> dict[str, object]:
        return {
            "schema": SCHEMA,
            "dataset": self.dataset,
            "title": self.title,
            "entity": dict(self.entity) if self.entity else None,
            "currency": self.currency,
            "columns": [c.to_dict() for c in self.columns],
            "rows": self.rows,
            "sources": self.sources,
            "cleaning": [
                {"rule": rule, "count": count, "detail": detail}
                for (rule, detail), count in self._cleaning.items()
            ],
            "checks": self.checks,
            "warnings": self.warnings,
            "missing": self.missing,
            "next": self.next,
        }


def datasets(**tables: Dataset) -> dict[str, object]:
    """The answer of a method that returns several tables."""
    return {"datasets": {name: table.to_dict() for name, table in tables.items()}}


def document(
    title: str,
    sections: Iterable[tuple[str, str, str]],
    origin: Mapping[str, str | None] | None = None,
) -> dict[str, object]:
    """The answer for prose: ``sections`` are ``(id, title, markdown)``."""
    seen: dict[str, int] = {}
    out = []
    for identifier, heading, markdown in sections:
        number = seen[identifier] = seen.get(identifier, 0) + 1
        out.append(
            {
                "id": identifier if number == 1 else f"{identifier}#{number}",
                "title": values.clean_text(heading) or identifier,
                "markdown": markdown,
            }
        )
    return {
        "document": {
            "title": title,
            "sections": out,
            "source": dict(origin) if origin else None,
        }
    }


def page(items: Sequence[Any], cursor: str | None, limit: int) -> tuple[list[Any], str | None]:
    """One page of ``items`` and the cursor of the next, or None at the end."""
    start = cursor_offset(cursor)
    end = start + limit
    return list(items[start:end]), (str(end) if end < len(items) else None)


def cursor_offset(cursor: str | None) -> int:
    from rustbar_edgar.errors import bad_request

    if cursor in (None, ""):
        return 0
    if not str(cursor).isdecimal() or len(str(cursor)) > 9:
        raise bad_request(f"bad cursor {cursor!r}")
    return int(cursor)
