import json

import pandas as pd
import pytest

from rustbar_edgar import dataset as ds
from rustbar_edgar.clean.values import jsonable
from rustbar_edgar.errors import ServiceError


def table():
    return ds.Dataset(
        "income_statement",
        "Income statement",
        [
            ds.Column("revenue", "Revenue", "money", "USD", "Income"),
            ds.Column("margin", "Margin", "percent"),
            ds.Column("filed", "Filed", "date"),
            ds.Column("name", "Name"),
        ],
        entity=ds.entity(320193, "APPLE INC", ["aapl", "AAPL", ""], ["Nasdaq", None]),
        currency="USD",
    )


def test_the_wire_shape():
    t = table()
    index = t.source("000032019326000123", "10-K", "2026-10-30", "2026-09-26", "https://x/y")
    assert t.source("0000320193-26-000123", url="https://x/y") == index == 0
    t.add_row(
        "FY2026",
        {"revenue": "$ 1,234", "margin": "25%", "filed": pd.Timestamp("2026-10-30")},
        src=[index, index],
        flags={"revenue": ["restated", "restated"]},
    )
    out = t.to_dict()
    assert list(out) == [
        "schema", "dataset", "title", "entity", "currency", "columns", "rows",
        "sources", "cleaning", "checks", "warnings", "missing", "next",
    ]
    assert out["entity"] == {
        "cik": "0000320193", "name": "Apple Inc.", "tickers": ["AAPL"], "exchanges": ["Nasdaq"]
    }
    assert out["rows"] == [
        {
            "key": "FY2026",
            "values": [1234, 0.25, "2026-10-30", None],
            "src": [0],
            "flags": {"revenue": ["restated"]},
        }
    ]
    assert out["columns"][0] == {
        "key": "revenue", "label": "Revenue", "type": "money", "unit": "USD",
        "group": "Income", "description": None,
    }
    assert out["sources"][0]["accession"] == "0000320193-26-000123"
    assert {c["rule"] for c in out["cleaning"]} == {"types"}
    json.dumps(jsonable(out), allow_nan=False)


def test_what_is_nulled_is_counted():
    t = table()
    t.add_row("a", [float("nan"), "N/A", "not a date", "—"])
    t.add_row("a", ["", None, "", ""])
    assert t.values_of("revenue") == [None, None]
    assert [r["key"] for r in t.rows] == ["a", "a#2"]
    rules = {(c["rule"], c["detail"]): c["count"] for c in t.to_dict()["cleaning"]}
    assert rules[("unreadable", "filed: set to null")] == 1
    assert rules[("nulls", "revenue: set to null")] == 1
    assert rules[("nulls", "margin: set to null")] == 1


def test_a_fraction_is_not_divided_again():
    t = ds.Dataset("d", "D", [ds.Column("p", "P", "percent")])
    t.add_row("a", [0.253])
    assert t.values_of("p") == [0.253]


def test_columns_added_later_and_empty_ones_dropped():
    t = ds.Dataset("d", "D", [ds.Column("a", "A", "money")])
    t.add_row("x", [0])
    t.add_column(ds.Column("b", "B", "money"))
    t.add_column(ds.Column("c", "C"))
    assert t.rows[0]["values"] == [0, None, None]
    t.drop_empty_columns()
    assert t.column_keys() == ["a", "c"]  # a true zero keeps its column
    assert t.rows[0]["values"] == [0, None]


def test_mistakes_by_a_method_are_loud():
    t = table()
    with pytest.raises(ValueError, match="no column"):
        t.add_row("a", {"revenu": 1})
    with pytest.raises(ValueError, match="values"):
        t.add_row("a", [1])
    with pytest.raises(ValueError, match="duplicate"):
        t.add_column(ds.Column("revenue", "again"))
    with pytest.raises(ValueError, match="unknown type"):
        ds.Column("k", "K", "number")


def test_urls_are_web_addresses_only():
    t = ds.Dataset("d", "D", [ds.Column("u", "U", "url")])
    for raw in ("javascript:alert(1)", "file:///etc/passwd", "https://a b", "https://sec.gov/x"):
        t.add_row(raw, [raw])
    assert t.values_of("u") == [None, None, None, "https://sec.gov/x"]


def test_identities_run_over_rows():
    keys = ("gross_profit", "revenue", "cost_of_revenue")
    t = ds.Dataset("d", "D", [ds.Column(k, k, "money") for k in keys])
    t.add_row("FY1", [4, 10, 6])
    t.add_row("FY2", [9, 10, 6])
    t.add_row("FY3", [None, 10, 6])
    t.run_checks()
    assert [(c["row"], c["ok"]) for c in t.checks] == [("FY1", True), ("FY2", False)]


def test_documents_and_several_datasets():
    doc = ds.document("T", [("a", "A", "x"), ("a", "", "y")])["document"]
    assert [(s["id"], s["title"]) for s in doc["sections"]] == [("a", "A"), ("a#2", "a")]
    assert doc["source"] is None
    assert list(ds.datasets(one=table())["datasets"]) == ["one"]


def test_paging():
    items = list(range(5))
    assert ds.page(items, None, 2) == ([0, 1], "2")
    assert ds.page(items, "4", 2) == ([4], None)
    assert ds.page(items, "99", 2) == ([], None)
    for bad in ("-1", "x", "1.5", "9" * 20):
        with pytest.raises(ServiceError):
            ds.page(items, bad, 2)
