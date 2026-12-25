"""Restatements, amendments, splits, scale slips and accounting identities."""

from datetime import date

from rustbar_edgar.clean import amendments, checks, facts, scale, splits
from rustbar_edgar.clean.facts import Fact

PERIOD = {"start": date(2025, 1, 1), "end": date(2025, 12, 31)}


def fact(value, accession="a", filed="2026-02-01", form="10-K", unit="USD", **more):
    return Fact(
        "Revenue", value, unit=unit, accession=accession, form=form,
        filed=date.fromisoformat(filed), **{**PERIOD, **more},
    )


def test_repeats_collapse_to_one_value():
    resolved, stats = facts.dedupe(
        [fact(100, "a"), fact(100, "b", "2027-02-01"), fact(100, "a")]
    )
    assert [r.value for r in resolved] == [100]
    assert (stats.collapsed, stats.restated, stats.conflicting) == (2, 0, 0)
    assert resolved[0].flags == ()
    assert resolved[0].accessions == ("a", "b")


def test_the_latest_filing_wins_and_the_first_is_kept():
    resolved, stats = facts.dedupe(
        [fact(120, "b", "2027-02-01"), fact(100, "a", "2026-02-01")]
    )
    assert resolved[0].value == 120
    assert resolved[0].first.value == 100
    assert resolved[0].fact.accession == "b"
    assert resolved[0].flags == ("restated",)
    assert stats.restated == 1


def test_an_amendment_filed_the_same_day_wins():
    resolved, _ = facts.dedupe(
        [fact(90, "z", "2026-02-01", "10-K/A"), fact(100, "a", "2026-02-01")]
    )
    assert resolved[0].value == 90


def test_rounding_is_not_a_restatement():
    precise = fact(1_234_567_000, "a", decimals=-3)
    rounded = fact(1_235_000_000, "b", "2027-02-01", decimals=-6)
    resolved, stats = facts.dedupe([precise, rounded])
    assert stats.restated == 0
    assert resolved[0].value == 1_234_567_000
    assert resolved[0].fact.accession == "b"
    # Without stated precision the trailing zeros tell the same story.
    assert facts.same_number(fact(1_234_567_000), fact(1_235_000_000))
    assert not facts.same_number(fact(100_000_000), fact(104_000_000))
    assert not facts.same_number(fact(1.25), fact(1.3))
    assert facts.same_number(fact(0), fact(0))
    assert not facts.same_number(fact(0), fact(1))
    assert not facts.same_number(fact("a"), fact("b"))


def test_a_missing_value_does_not_replace_a_real_one():
    resolved, stats = facts.dedupe([fact(100, "a"), fact(None, "b", "2027-02-01")])
    assert resolved[0].value == 100 and stats.restated == 0
    assert facts.dedupe([fact(None)])[0][0].value is None


def test_one_filing_contradicting_itself_is_flagged():
    resolved, stats = facts.dedupe([fact(100, "a"), fact(250, "a")])
    assert stats.conflicting == 1
    assert "conflicting" in resolved[0].flags


def test_different_units_periods_and_dimensions_stay_apart():
    different = [
        fact(1),
        fact(2, unit="EUR"),
        fact(3, start=date(2025, 10, 1)),
        fact(4, dims=(("segment", "Americas"),)),
        fact(5, start=None),
    ]
    assert len(facts.dedupe(different)[0]) == 5
    swapped = [
        fact(1, dims=(("a", "1"), ("b", "2"))),
        fact(1, dims=(("b", "2"), ("a", "1"))),
    ]
    assert len(facts.dedupe(swapped)[0]) == 1
    assert facts.dedupe([]) == ([], facts.DedupeStats())


class Entry:
    def __init__(self, who, value, accession, form="4", filed="2026-01-05"):
        self.who, self.value = who, value
        self.accession, self.form, self.filed = accession, form, date.fromisoformat(filed)


def amend(records):
    kept, dropped = amendments.apply_amendments(
        records,
        key=lambda r: r.who,
        accession=lambda r: r.accession,
        form=lambda r: r.form,
        filed=lambda r: r.filed,
    )
    return [(r.who, r.value) for r in kept], dropped


def test_an_amendment_replaces_only_its_own_content():
    records = [
        Entry("cook", 1, "a"),
        Entry("cook", 1, "a"),  # two equal trades in one filing both stand
        Entry("maestri", 2, "b"),
        Entry("cook", 3, "c", "4/A", "2026-01-09"),
    ]
    assert amend(records) == ([("maestri", 2), ("cook", 3)], 2)


def test_the_latest_amendment_wins_and_later_originals_stand():
    records = [
        Entry("cook", 1, "a"),
        Entry("cook", 2, "b", "4/A", "2026-01-06"),
        Entry("cook", 3, "c", "4/A", "2026-01-07"),
        Entry("cook", 4, "d", "4", "2026-03-01"),
    ]
    assert amend(records) == ([("cook", 3), ("cook", 4)], 2)
    assert amend([]) == ([], 0)
    assert amendments.base_form("10-K/A") == "10-K"
    assert amendments.is_amendment(" 8-k/a ") and not amendments.is_amendment(None)


def shares(value, start, end, filed, accession, unit="shares"):
    return Fact(
        "Shares", value, date.fromisoformat(end), date.fromisoformat(start), unit,
        accession=accession, filed=date.fromisoformat(filed),
    )


def test_a_split_is_found_from_restated_share_counts_and_applied():
    before = shares(100, "2025-01-01", "2025-03-31", "2025-05-01", "a")
    after = shares(400, "2025-01-01", "2025-03-31", "2026-05-01", "b")
    found = splits.find_splits([before, after])
    assert [(s.date, s.ratio) for s in found] == [(date(2026, 5, 1), 4)]

    eps = shares(8.0, "2025-01-01", "2025-03-31", "2025-05-01", "a", "USD/shares")
    money = Fact("Revenue", 500, date(2025, 3, 31), unit="USD", filed=date(2025, 5, 1))
    adjusted, count = splits.adjust_facts([before, after, eps, money], found)
    assert [f.value for f in adjusted] == [400, 400, 2.0, 500]
    assert count == 2
    assert adjusted[0].flags == ("split_adjusted",) and adjusted[1].flags == ()
    # Once adjusted the comparative is a repeat, not a restatement.
    assert facts.dedupe(adjusted[:2])[1].restated == 0


def test_the_stated_ratio_dates_the_split():
    before = shares(100, "2025-01-01", "2025-03-31", "2025-05-01", "a")
    after = shares(10, "2025-01-01", "2025-03-31", "2026-05-01", "b")
    found = splits.find_splits([before, after], [(date(2025, 8, 15), 10.0)])
    assert [(s.date, s.ratio) for s in found] == [(date(2025, 8, 15), 0.1)]
    assert splits.adjust_value(100, "shares", date(2025, 5, 1), found) == (10, True)
    assert splits.adjust_value(1.0, "per_share", date(2025, 5, 1), found) == (10.0, True)
    assert splits.adjust_value(100, "shares", date(2025, 9, 1), found) == (100, False)
    assert splits.adjust_value(None, "shares", date(2025, 5, 1), found) == (None, False)


def test_an_ordinary_restatement_is_not_a_split():
    before = shares(1000, "2025-01-01", "2025-03-31", "2025-05-01", "a")
    after = shares(1013, "2025-01-01", "2025-03-31", "2026-05-01", "b")
    assert splits.find_splits([before, after]) == []
    assert splits.find_splits([], [(date(2024, 6, 10), 10.0)]) == [
        splits.Split(date(2024, 6, 10), 10.0)
    ]
    assert splits.find_splits([], [(date(2024, 1, 1), 1.0), (date(2024, 1, 1), 0)]) == []
    assert splits.share_kind("USD per share") == "per_share"
    assert splits.share_kind("USD") is None


def test_scale_slips_are_found_and_nothing_else():
    assert scale.scale_slips([100, 110, 120_000, 130, 140]) == [2]
    assert scale.scale_slips([5_000_000, 5_100_000, 5_200, 5_300_000]) == [2]
    assert scale.scale_slips([1, 2, 4, 9, 20, 45]) == []  # fast growth
    assert scale.scale_slips([10, 10_000, 10_000_000]) == []  # no agreement
    assert scale.scale_slips([None, 0, 7]) == []
    assert scale.scale_slips([]) == []


def test_13f_values_in_thousands_become_dollars():
    counts = [1000, 2000, 500]
    thousands, dollars = [150, 600, 200], [150_000, 600_000, 200_000]
    assert scale.thirteenf_factor(thousands, counts, date(2022, 11, 14)) == 1000
    assert scale.thirteenf_factor(dollars, counts, date(2023, 2, 14)) == 1
    assert scale.thirteenf_factor(thousands, counts, date(2024, 2, 14)) == 1000  # late filer
    assert scale.thirteenf_factor(dollars, counts, date(2022, 2, 14)) == 1  # early filer
    assert scale.thirteenf_factor([], [], date(2022, 2, 14)) == 1000
    assert scale.thirteenf_factor([None], [None], date(2025, 2, 14)) == 1


def test_identities_show_failures():
    good = {
        "total_assets": 500_000_000, "total_liabilities_and_equity": 500_000_000,
        "total_liabilities": 300_000_000, "total_equity": 200_000_000,
    }
    assert [c["ok"] for c in checks.check_row("FY2025", good)] == [True, True]
    bad = dict(good, total_equity=150_000_000)
    failed = [c for c in checks.check_row("FY2025", bad) if not c["ok"]]
    assert failed[0]["difference"] == 50_000_000
    assert failed[0]["row"] == "FY2025"


def test_rounding_to_millions_is_allowed_but_not_more():
    row = {"gross_profit": 41_000_000, "revenue": 100_000_000, "cost_of_revenue": 58_000_000}
    assert checks.check_row("q", row)[0]["ok"]
    row["gross_profit"] = 30_000_000
    assert not checks.check_row("q", row)[0]["ok"]


def test_a_check_with_a_missing_figure_is_not_run():
    assert checks.check_row("q", {}) == []
    assert checks.check_row("q", {"gross_profit": 1, "revenue": 3}) == []
    assert checks.identity("x", "q", "n/a", [(1, 2)]) is None
    assert checks.identity("x", "q", 1, []) is None
    assert checks.identity("x", "q", "1,000", [(1, "600"), (1, 400.0)])["ok"]
