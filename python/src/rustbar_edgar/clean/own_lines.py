"""Lines a company names in its own words, read from its cash flow statement.

SEC's companyfacts has standard names only, so Toyota's, Shell's, Alibaba's and NextEra's
capital spending is not in it. Their statements have it, tied by the filing's own
arithmetic (the calculation linkbase) to the investing total. Which of its lines it is:
the ones that give, for a year both have, the figure an earlier report gave under the
standard name; without such a year, those that say they buy property or equipment.
"""

from __future__ import annotations

import re
from collections.abc import Mapping
from datetime import date
from itertools import combinations
from typing import Any, NamedTuple

from rustbar_edgar.clean.values import clean_text, to_date

_INVESTING = re.compile(
    r"^(?:us-gaap:NetCashProvidedByUsedInInvestingActivities(?:ContinuingOperations)?"
    r"|ifrs-full:CashFlowsFromUsedInInvestingActivities(?:ContinuingOperations)?)$")
#: What a capital expenditure buys.
_ASSETS = re.compile(
    r"\bproperty\b|\bproperties\b|\bplants?\b|\bequipment\b|\bpremises\b|\bfixed assets?\b"
    r"|\bcapital (?:expenditures?|spending|investments?)\b|\bproductive assets?\b"
    r"|\btangible (?:fixed )?assets?\b|\bindependent power\b|\bvessels?\b|\baircraft\b|\bflight equipment\b", re.I)
#: Money coming in, or spent on something else.
_OTHER = re.compile(
    r"\bbusiness(?:es)?\b|\bsubsidiar|\bsecurities\b|\bdeposits?\b|\bderivative|\bloans?\b|\breceivables?\b"
    r"|\baffiliate|\bassociates?\b|\bjoint venture|\bnot yet paid\b|\bnon ?cash\b|\bincurred but\b|\bchange in\b"
    r"|\binvestment propert|\breal estate\b|\bgovernment grant|\breimburse|\bcontributions? (?:in|to)\b", re.I)
_IN = re.compile(r"\bproceeds?\b|\bdisposals?\b|\bdispositions?\b|\bsales? of\b|\breceipts?\b|\bretirements?\b", re.I)
_NET = re.compile(r"\bnet\b|\bpurchases? \(?sales?\b|\bless\b", re.I)
#: Machines bought to be let are apart from what a company uses, as Caterpillar and Deere tag it.
_LET = re.compile(r"\b(?:on|under|for|held for) (?:operating )?leases?\b|\bleased to (?:others|customers)\b"
                  r"|\brental (?:equipment|fleet)\b", re.I)
_EXCLUDING = re.compile(r"\b(?:excluding|excl|other than|except|not including)\b.*", re.I)


class OwnLine(NamedTuple):
    concept: str
    label: str
    #: (start, end) -> what was spent, positive.
    spent: dict[tuple[date, date], float]
    unit: str


def _words(concept: str) -> str:
    local = concept.partition(":")[2]
    return " ".join(re.findall(r"[A-Z]+(?![a-z])|[A-Z]?[a-z]+|\d+", local))


def buys_assets(concept: str, label: str) -> bool:
    """Whether a line of the investing section is capital spending, by its name and label."""
    said = [_EXCLUDING.sub("", text) for text in (_words(concept), label or "")]
    # A company may name a line loosely and print it plainly, or the reverse.
    if not any(_ASSETS.search(text) for text in said) or any(_OTHER.search(t) for t in said):
        return False
    if any(_LET.search(t) for t in said):
        return False
    return not any(_IN.search(t) for t in said) or any(_NET.search(t) for t in said)


def investing_lines(xbrl: Any, unit_of: Any) -> list[OwnLine]:
    """The outflows a filing adds up to its cash used in investing."""
    parts: dict[str, float] = {}
    for tree in xbrl.calculation_trees.values():
        nodes = {k.replace("_", ":", 1): n for k, n in tree.all_nodes.items()}
        for name, node in nodes.items():
            if not _INVESTING.match(name) or len(node.children) < 2:
                continue
            queue = [(c.replace("_", ":", 1), 1.0) for c in node.children]
            while queue:
                child, sign = queue.pop()
                part = nodes.get(child)
                weight = sign * float(getattr(part, "weight", None) or 1.0)
                # A subtotal stands for its parts only where it is not itself named.
                if part is not None and part.children and _INVESTING.match(child):
                    queue += [(c.replace("_", ":", 1), weight) for c in part.children]
                else:
                    parts.setdefault(child, weight)
    if not parts:
        return []
    # Alibaba states its newest year in yuan and in dollars: a line for each.
    spent: dict[tuple[str, str], dict[tuple[date, date], float]] = {}
    for item in xbrl._facts.values():
        concept = item.element_id.replace("_", ":", 1) if ":" not in item.element_id else item.element_id
        context = xbrl.contexts.get(item.context_ref)
        if concept not in parts or context is None or context.dimensions or item.numeric_value is None:
            continue
        start, end = to_date(context.period.get("startDate")), to_date(context.period.get("endDate"))
        if start and end:
            unit = unit_of(xbrl.units.get(item.unit_ref))
            spent.setdefault((concept, unit), {})[start, end] = -parts[concept] * float(item.numeric_value)
    out = []
    for (concept, unit), amounts in spent.items():
        element = xbrl.element_catalog.get(concept.replace(":", "_", 1))
        labels = getattr(element, "labels", None) or {}
        label = next((v for role in ("/terseLabel", "/verboseLabel", "/totalLabel", "/label")
                      for k, v in labels.items() if k.endswith(role)), None)
        out.append(OwnLine(concept, clean_text(label) or _words(concept), amounts, unit))
    return out


def _same(a: float, b: float) -> bool:
    return abs(a - b) <= max(1e-6 * abs(b), 0.51)


def proven(lines: list[OwnLine], known: Mapping[tuple[date, date], float]) -> list[OwnLine] | None:
    """The lines that together give what the standard name gave for the same periods."""
    years = [p for p in known if known[p] and any(p in line.spent for line in lines)]
    if not years:
        return None
    # Only what buys things of some kind: any sum can be met by chance among enough lines.
    able = [x for x in lines if any(v > 0 for v in x.spent.values())
            and any(_ASSETS.search(_EXCLUDING.sub("", t)) for t in (_words(x.concept), x.label))][:10]
    for size in range(1, min(4, len(able)) + 1):
        for some in combinations(able, size):
            if all(_same(sum(x.spent.get(p, 0.0) for x in some), known[p]) for p in years):
                return list(some)
    return None


def capital_spending(
    lines: list[OwnLine], known: Mapping[tuple[date, date], float] | None = None,
    chosen: frozenset[str] = frozenset(),
) -> list[OwnLine]:
    """The lines that are capital spending; ``chosen`` are concepts proven in another report."""
    if chosen and (same := [x for x in lines if x.concept in chosen]):
        return same
    if known and (found := proven(lines, known)):
        return found
    return [x for x in lines if buys_assets(x.concept, x.label)]
