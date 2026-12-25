"""Faults found by reading every page of some seventy filings against the filings themselves."""

from types import SimpleNamespace

from rustbar_edgar.clean.facts import subtotals
from rustbar_edgar.methods import segments
from rustbar_edgar.methods.events import _is_percent
from rustbar_edgar.methods.filers import one_row_each


def test_a_change_in_dollars_is_no_percentage():
    # ExxonMobil: earnings of the year to date, the year before, and between them.
    row = ["23,434", "22,546", "888"]
    assert not _is_percent("Change vs YTD 2025", row, 2)
    assert _is_percent("Change", ["1,100", "1,000", "10"], 2)
    assert _is_percent("Change", ["1,100", "1,000", "10%"], 2)
    assert _is_percent("O/(U) %", ["5", "5", "0"], 2)
    assert not _is_percent("2026", row, 0)


def test_an_issuers_total_is_not_one_more_investment():
    def row(identifier, value, name="", kind="Unclassified"):
        return {"identifier": identifier, "fair_value": value, "company_name": name,
                "investment_type": kind}

    rows = one_row_each([
        row("Ivy Hill, L.P. | Affiliated Issuer", 3066),
        row("Ivy Hill, L.P. | Member interest | Affiliated Issuer", 2066, "Ivy Hill, L.P.", "Member interest"),
        row("Ivy Hill, L.P. | Subordinated revolving loan | Affiliated Issuer", 1000,
            "Subordinated", "revolving loan"),
        row("Alone, Inc.", 5, "Alone, Inc."),
        row("Edge, LLC | Affiliated Issuer", 63, "Edge, LLC"),
        row("Edge, LLC, First lien loan 2 | Affiliated Issuer", 34, "Edge, LLC", "First lien loan"),
        row("Team LLC | Common interests", 15, "Team LLC"),
    ])
    assert [r["fair_value"] for r in rows] == [2066, 1000, 5, 34, 15]
    assert (rows[1]["company_name"], rows[1]["investment_type"]) == (
        "Ivy Hill, L.P.", "Subordinated revolving loan")


def test_one_column_is_one_concept():
    # Berkshire: two groups of all revenue, and contracts by product beside them.
    found = {"insurance": {"revenue": {0: 322}}, "railroad": {"revenue": {0: 50, 1: 45}},
             "retail": {"revenue": {1: 61}}, "autos": {"revenue": {1: 11}}}
    first, contracts = segments._one_measure(found, {"revenue": (0, 372)})
    assert first == {"insurance": {"revenue": 322}, "railroad": {"revenue": 50}}
    assert contracts == {"retail": {"revenue": 61}, "autos": {"revenue": 11}}


def test_a_group_shown_over_its_parts_is_a_subtotal():
    node = lambda *children: SimpleNamespace(children=list(children))  # noqa: E731
    tree = SimpleNamespace(all_nodes={"unh_Optum": node("unh_OptumRx", "unh_OptumHealth"),
                                      "unh_OptumRx": node(), "unh_OptumHealth": node()})
    xbrl = SimpleNamespace(presentation_trees={"r": tree})
    assert segments._parents(xbrl, {"unh:Optum", "unh:OptumRx", "unh:OptumHealth"}) == {"unh:Optum"}


def test_sums_of_parts():
    assert subtotals({"products": 60, "iphone": 40, "mac": 15, "ipad": 5, "services": 21}) == {"products"}
    assert subtotals({"a": 5, "b": 5}) == set()
    assert subtotals({f"m{i}": 2**i for i in range(14)} | {"all": 2**14 - 1}) == {"all"}


def test_names_are_those_printed():
    def label(**labels):
        roles = {f"http://www.xbrl.org/2003/role/{k}": v for k, v in labels.items()}
        xbrl = SimpleNamespace(element_catalog={"ko_X": SimpleNamespace(labels=roles)})
        return segments._label(xbrl, "ko:X")

    assert label(terseLabel="Asia Pacific", label="A. Pacific [Member]") == "Asia Pacific"
    assert label(label="All Other [member]") == "All Other"
