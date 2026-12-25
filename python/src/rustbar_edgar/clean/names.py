"""One spelling for people and firms, fixed-width identifiers for both."""

from __future__ import annotations

import re
import string
from typing import Any, Literal

from rustbar_edgar.clean.values import clean_text

# --- identifiers -----------------------------------------------------------

_ACCESSION = re.compile(r"(\d{10})-?(\d{2})-?(\d{6})")


def cik10(value: Any) -> str | None:
    """A CIK as ten digits, or None."""
    if isinstance(value, bool):
        return None
    if isinstance(value, int):
        number = value
    elif isinstance(value, float):
        if not value.is_integer():
            return None
        number = int(value)
    else:
        text = clean_text(value)
        if text is None:
            return None
        match = re.fullmatch(r"(?:CIK[\s:#-]*)?(\d{1,10})", text, re.IGNORECASE)
        if not match:
            return None
        number = int(match.group(1))
    return f"{number:010d}" if 0 < number <= 9_999_999_999 else None


def accession(value: Any) -> str | None:
    """An accession number in its dashed form, or None."""
    text = clean_text(value)
    if text is None:
        return None
    match = _ACCESSION.fullmatch(text)
    return "-".join(match.groups()) if match else None


_CUSIP_VALUES = {ch: i for i, ch in enumerate(string.digits + string.ascii_uppercase + "*@#")}


def cusip_check_digit(body: str) -> int | None:
    """The ninth character of a CUSIP, from the first eight."""
    if len(body) != 8 or any(ch not in _CUSIP_VALUES for ch in body):
        return None
    total = 0
    for position, ch in enumerate(body):
        value = _CUSIP_VALUES[ch] * (2 if position % 2 else 1)
        total += value // 10 + value % 10
    return (10 - total % 10) % 10


def cusip(value: Any) -> tuple[str | None, bool]:
    """``(cusip, valid)``: nine characters with a good check digit, or flagged.

    Leading zeros lost to a spreadsheet are restored only when the check digit
    then agrees. Placeholders (all zeros, all nines) are no CUSIP at all.
    """
    text = clean_text(value)
    if text is None:
        return None, False
    text = re.sub(r"[\s-]", "", text).upper()
    if not text or set(text) <= {"0"} or set(text) <= {"9"}:
        return None, False

    def ok(candidate: str) -> bool:
        check = cusip_check_digit(candidate[:8])
        return len(candidate) == 9 and check is not None and candidate[8] == str(check)

    if ok(text):
        return text, True
    if 6 <= len(text) < 9 and ok(text.zfill(9)):
        return text.zfill(9), True
    return text, False


def ticker(value: Any) -> str | None:
    """SEC's spelling of a ticker: upper case, classes joined by a dash."""
    text = clean_text(value)
    if text is None:
        return None
    text = text.upper().replace(".", "-").replace("/", "-").replace(" ", "-")
    return text if re.fullmatch(r"[A-Z0-9]{1,10}(-[A-Z0-9+]{1,4})*", text) else None


# --- names -----------------------------------------------------------------

_SUFFIXES = {
    "jr": "Jr.", "sr": "Sr.", "ii": "II", "iii": "III", "iv": "IV", "v": "V",
    "vi": "VI", "md": "M.D.", "phd": "Ph.D.", "cpa": "CPA", "esq": "Esq.",
}
_PARTICLES = frozenset(
    "van von de del della der den da das di dos du el la le mac mc st san santa ter ten al bin ben".split()
)
_FIRM_WORDS = frozenset(
    "llc llp lp lllp inc incorporated corp corporation co company ltd limited plc trust fund funds "
    "partners partnership capital management holdings holding group bank bancorp advisors advisers "
    "associates investments investment ventures foundation enterprises international sa ag nv bv "
    "gmbh se spa ab oy asa pte kk sarl sicav ucits reit etf financial securities insurance "
    "university pension retirement system fiduciary equity equities asset assets wealth global master".split()
)
# Legal forms and other words with a fixed spelling.
_FIXED = {
    "llc": "LLC", "llp": "LLP", "lp": "LP", "lllp": "LLLP", "plc": "PLC", "inc": "Inc.",
    "corp": "Corp.", "co": "Co.", "ltd": "Ltd.", "sa": "SA", "ag": "AG", "nv": "NV",
    "bv": "BV", "se": "SE", "gmbh": "GmbH", "spa": "SpA", "na": "N.A.", "usa": "USA",
    "us": "US", "uk": "UK", "etf": "ETF", "etfs": "ETFs", "reit": "REIT", "ii": "II",
    "iii": "III", "iv": "IV", "vi": "VI", "ibm": "IBM", "aig": "AIG", "sec": "SEC",
    "adr": "ADR", "ab": "AB",
}
_MINOR = frozenset("and of the for de la von van der".split())


def _cap(word: str) -> str:
    """Title-case one word of an all-capitals (or all-lower) name."""
    for mark in ("-", "'", "’"):
        if mark in word:
            head, _, tail = word.partition(mark)
            # O'Brien and D'Amico, but Macy's and Moody's.
            if mark != "-" and len(tail) <= 1:
                return f"{_cap(head)}{mark}{tail.lower()}"
            return f"{_cap(head)}{mark}{_cap(tail)}"
    lower = word.lower()
    if lower.startswith("mc") and len(lower) > 2:
        return "Mc" + lower[2].upper() + lower[3:]
    return lower[:1].upper() + lower[1:]


def _monocase(text: str) -> bool:
    return text == text.upper() or text == text.lower()


def firm_name(value: Any) -> str | None:
    """A firm's name with one spelling of its case and legal form."""
    text = clean_text(value)
    if text is None:
        return None
    # EDGAR tags the state of incorporation on: "APPLE INC /CA/", "FOO CO \DE\".
    text = re.sub(r"\s*[/\\][A-Za-z]{2,4}[/\\]?\s*$", "", text).strip() or text
    recase = _monocase(text)
    words = []
    for index, word in enumerate(text.split()):
        core = word.strip(",.")
        key = core.replace(".", "").lower()
        trailing = "," if word.endswith(",") else ""
        legal = key in _FIXED and (index > 0 or key in ("ibm", "aig", "us", "uk"))
        if legal:
            fixed = _FIXED[key]
        elif not recase:
            words.append(word)
            continue
        elif key == "&" or not core:
            words.append(word)
            continue
        elif index and key in _MINOR:
            fixed = key
        elif len(key) <= 4 and key.isalpha() and not set(key) & set("aeiouy"):
            fixed = core.upper()
        elif re.fullmatch(r"(?:[A-Za-z]\.){2,}", word.rstrip(",")):
            fixed = word.rstrip(",").upper()
        elif any(ch.isdigit() for ch in core):
            fixed = core.upper() if len(core) <= 4 else _cap(core)
        else:
            fixed = _cap(core) + ("." if word.rstrip(",").endswith(".") else "")
        words.append(fixed + trailing)
    return " ".join(words)


def is_firm(value: Any) -> bool:
    text = clean_text(value)
    if text is None:
        return False
    words = [w.replace(".", "").lower() for w in re.split(r"[\s,]+", text) if w]
    return any(w in _FIRM_WORDS for w in words) or "&" in words or any(c.isdigit() for c in text)


def _suffix_key(token: str) -> str:
    return token.replace(".", "").replace(",", "").lower()


def _is_initial(token: str) -> bool:
    return len(token.rstrip(".")) == 1 and token[0].isalpha()


def person_name(value: Any, order: Literal["last_first", "first_last"] = "last_first") -> str | None:
    """``Cook Timothy D`` and ``COOK, TIMOTHY D.`` become ``Timothy D. Cook``.

    ``order`` says how the source writes it: EDGAR's owner names are surname
    first, proxy tables are not. Firms passed here get :func:`firm_name`.
    """
    text = clean_text(value)
    if text is None:
        return None
    if is_firm(text):
        return firm_name(text)
    recase = _monocase(text)

    suffixes: list[str] = []
    pieces = [p.strip() for p in text.split(",") if p.strip()]
    while len(pieces) > 1 and all(_suffix_key(t) in _SUFFIXES for t in pieces[-1].split()):
        suffixes = [_SUFFIXES[_suffix_key(t)] for t in pieces.pop().split()] + suffixes

    if len(pieces) > 1:
        surname = pieces[0].split()
        given = " ".join(pieces[1:]).split()
    else:
        tokens = pieces[0].split() if pieces else []
        found: list[str] = []
        kept: list[str] = []
        for position, token in enumerate(tokens):
            key = _suffix_key(token)
            # "V" and "IV" are suffixes only at the end, never a leading name.
            if key in _SUFFIXES and position >= 2:
                found.append(_SUFFIXES[key])
            else:
                kept.append(token)
        suffixes = found + suffixes
        if len(kept) < 2:
            surname, given = kept, []
        else:
            already_first = order == "first_last" or (
                len(kept) >= 3 and _is_initial(kept[1]) and not _is_initial(kept[-1])
            )
            if already_first:
                cut = len(kept) - 1
                while cut > 1 and kept[cut - 1].lower().rstrip(".") in _PARTICLES:
                    cut -= 1
                surname, given = kept[cut:], kept[:cut]
            else:
                cut = 1
                while cut < len(kept) - 1 and kept[cut - 1].lower().rstrip(".") in _PARTICLES:
                    cut += 1
                surname, given = kept[:cut], kept[cut:]

    def spell(token: str) -> str:
        if _is_initial(token):
            return token[0].upper() + "."
        return _cap(token) if recase else token

    name = " ".join([*(spell(t) for t in given), *(_cap(t) if recase else t for t in surname)])
    if suffixes:
        name = f"{name} {' '.join(suffixes)}"
    return name or None


_LEGAL = frozenset(
    "inc incorporated corp corporation co company ltd limited plc llc llp lp sa ag nv se "
    "holdings holding group the class cl com common stock new de".split()
)


def name_key(value: Any) -> str:
    """A key for matching the same firm written differently."""
    text = clean_text(value) or ""
    text = re.sub(r"\s*[/\\][A-Za-z]{2,4}[/\\]?\s*$", "", text)
    text = text.casefold().replace("&", " and ").replace(".", "").replace("'", "")
    words = re.findall(r"[^\W_]+", text)
    core = [w for w in words if w not in _LEGAL]
    while core and core[-1] == "and":
        core.pop()
    return " ".join(core or words)
